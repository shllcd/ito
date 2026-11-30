use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::BoxError;
use crate::plugin::{ErasedPlugin, Plugin, start_order};
use crate::resource::Resource;
use crate::shutdown::Shutdown;
use crate::tasks::Tasks;

const DEFAULT_TASK_GRACE_SECS: u64 = 10;

pub struct Setup {
    name: String,
    resources: Resources,
    shutdown: Shutdown,
    tasks: Tasks,
}

impl Setup {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn shutdown(&self) -> &Shutdown {
        &self.shutdown
    }

    #[must_use]
    pub fn tasks(&self) -> &Tasks {
        &self.tasks
    }

    pub fn provide<T: Send + Sync + 'static>(&mut self, value: T) {
        self.resources.0.insert(TypeId::of::<T>(), Arc::new(value));
    }

    #[must_use]
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.resources.get()
    }

    fn has(&self, resource: Resource) -> bool {
        self.resources.0.contains_key(&resource.id())
    }
}

#[derive(Default)]
struct Resources(HashMap<TypeId, Arc<dyn Any + Send + Sync>>);

impl Resources {
    fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.0.get(&TypeId::of::<T>()).and_then(|value| value.downcast_ref())
    }
}

pub struct App {
    setup: Setup,
    task_grace: Duration,
    plugins: Vec<Box<dyn ErasedPlugin>>,
}

impl App {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        let resources = Resources::default();
        let shutdown = Shutdown::default();
        let tasks = Tasks::new();
        let setup = Setup { name: name.into(), resources, shutdown, tasks };
        let task_grace = Duration::from_secs(DEFAULT_TASK_GRACE_SECS);
        Self { setup, task_grace, plugins: Vec::new() }
    }

    #[must_use]
    pub fn plugin(mut self, plugin: impl Plugin) -> Self {
        self.plugins.push(Box::new(plugin));
        self
    }

    #[must_use]
    pub fn task_grace(mut self, task_grace: Duration) -> Self {
        self.task_grace = task_grace;
        self
    }

    pub fn plugin_order(&self) -> Result<Vec<&'static str>, BoxError> {
        let order = start_order(&self.plugins)?;
        let mut names = Vec::with_capacity(order.len());
        for index in order {
            if let Some(plugin) = self.plugins.get(index) {
                names.push(plugin.plugin_name());
            }
        }
        Ok(names)
    }

    pub async fn start(self) -> Result<Running, BoxError> {
        let order = start_order(&self.plugins)?;
        let Self { mut setup, task_grace, plugins } = self;
        setup.tasks.start(task_grace);

        let mut slots: Vec<Option<Box<dyn ErasedPlugin>>> = plugins.into_iter().map(Some).collect();
        let mut started: Vec<Box<dyn ErasedPlugin>> = Vec::with_capacity(slots.len());

        for index in order {
            let Some(mut plugin) = slots.get_mut(index).and_then(Option::take) else { continue };
            let outcome = start_one(plugin.as_mut(), &mut setup).await;
            if let Err(error) = outcome {
                let name = plugin.plugin_name();
                setup.tasks.drain().await;
                plugin.stop_erased().await;
                stop_plugins(&mut started).await;
                return Err(format!("plugin {name}: {error}").into());
            }
            started.push(plugin);
        }

        Ok(Running(Arc::new(Inner {
            name: setup.name,
            resources: setup.resources,
            shutdown: setup.shutdown,
            tasks: setup.tasks,
            plugins: tokio::sync::Mutex::new(started),
        })))
    }

    pub async fn serve<F, Fut>(self, serve: F) -> Result<(), BoxError>
    where
        F: FnOnce(Running) -> Fut,
        Fut: Future<Output = Result<(), BoxError>>,
    {
        self.setup.shutdown.on_signal();
        let running = self.start().await?;
        let served = serve(running.clone()).await;
        running.stop().await;
        served
    }
}

async fn start_one(plugin: &mut dyn ErasedPlugin, setup: &mut Setup) -> Result<(), BoxError> {
    plugin.start_erased(setup).await?;
    let provided = plugin.declared_provides();
    if let Some(missing) = provided.into_iter().find(|resource| !setup.has(*resource)) {
        let res_name = missing.name();
        return Err(format!("declared {res_name} but did not provide it").into());
    }
    Ok(())
}

async fn stop_plugins(plugins: &mut [Box<dyn ErasedPlugin>]) {
    for plugin in plugins.iter_mut().rev() {
        plugin.stop_erased().await;
    }
}

struct Inner {
    name: String,
    resources: Resources,
    shutdown: Shutdown,
    tasks: Tasks,
    plugins: tokio::sync::Mutex<Vec<Box<dyn ErasedPlugin>>>,
}

#[derive(Clone)]
pub struct Running(Arc<Inner>);

impl Running {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.0.name
    }

    #[must_use]
    pub fn shutdown(&self) -> &Shutdown {
        &self.0.shutdown
    }

    #[must_use]
    pub fn tasks(&self) -> &Tasks {
        &self.0.tasks
    }

    #[must_use]
    pub fn resource<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.0.resources.get()
    }

    pub async fn stop(&self) {
        self.0.shutdown.trigger();
        self.0.tasks.drain().await;
        stop_plugins(&mut self.0.plugins.lock().await).await;
    }
}
