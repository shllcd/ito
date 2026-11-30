use crate::app::Setup;
use crate::resource::Resource;
use crate::{BoxError, BoxFuture};

pub trait Plugin: Send + 'static {
    fn name(&self) -> &'static str;

    fn provides(&self) -> Vec<Resource> {
        Vec::new()
    }

    fn requires(&self) -> Vec<Resource> {
        Vec::new()
    }

    fn start(&mut self, setup: &mut Setup) -> impl Future<Output = Result<(), BoxError>> + Send;

    fn stop(&mut self) -> impl Future<Output = ()> + Send {
        async {}
    }
}

pub(crate) trait ErasedPlugin: Send {
    fn plugin_name(&self) -> &'static str;
    fn declared_provides(&self) -> Vec<Resource>;
    fn declared_requires(&self) -> Vec<Resource>;
    fn start_erased<'a>(&'a mut self, setup: &'a mut Setup) -> BoxFuture<'a, Result<(), BoxError>>;
    fn stop_erased(&mut self) -> BoxFuture<'_, ()>;
}

impl<P: Plugin> ErasedPlugin for P {
    fn plugin_name(&self) -> &'static str {
        self.name()
    }

    fn declared_provides(&self) -> Vec<Resource> {
        self.provides()
    }

    fn declared_requires(&self) -> Vec<Resource> {
        self.requires()
    }

    fn start_erased<'a>(&'a mut self, setup: &'a mut Setup) -> BoxFuture<'a, Result<(), BoxError>> {
        Box::pin(self.start(setup))
    }

    fn stop_erased(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.stop())
    }
}

type PluginList<'a> = &'a [Box<dyn ErasedPlugin>];

pub(crate) fn start_order(plugins: PluginList<'_>) -> Result<Vec<usize>, BoxError> {
    let providers = collect_providers(plugins)?;
    let depends_on = build_deps(plugins, &providers)?;
    resolve_order(plugins, &depends_on)
}

fn collect_providers(plugins: PluginList<'_>) -> Result<Vec<(Resource, usize)>, BoxError> {
    let mut providers: Vec<(Resource, usize)> = Vec::new();
    for (index, plugin) in plugins.iter().enumerate() {
        for resource in plugin.declared_provides() {
            if let Some((_, existing)) = providers.iter().find(|(res, _)| *res == resource) {
                let first = plugins[*existing].plugin_name();
                let second = plugin.plugin_name();
                let res_name = resource.name();
                return Err(format!("resource {res_name} provided by both {first} and {second}").into());
            }
            providers.push((resource, index));
        }
    }
    Ok(providers)
}

type ProviderList<'a> = &'a [(Resource, usize)];
type DepGraph = Vec<Vec<usize>>;

fn build_deps(plugins: PluginList<'_>, providers: ProviderList<'_>) -> Result<DepGraph, BoxError> {
    let mut depends_on = Vec::with_capacity(plugins.len());
    for (index, plugin) in plugins.iter().enumerate() {
        let mut deps = Vec::new();
        for resource in plugin.declared_requires() {
            let Some((_, provider)) = providers.iter().find(|(res, _)| *res == resource) else {
                let who = plugin.plugin_name();
                let res_name = resource.name();
                return Err(format!("plugin {who} requires {res_name}, which no plugin provides").into());
            };
            if *provider != index {
                deps.push(*provider);
            }
        }
        depends_on.push(deps);
    }
    Ok(depends_on)
}

fn resolve_order(plugins: PluginList<'_>, depends_on: &[Vec<usize>]) -> Result<Vec<usize>, BoxError> {
    let mut order = Vec::with_capacity(plugins.len());
    while order.len() < plugins.len() {
        let next = (0..plugins.len()).find(|index| is_ready(*index, &order, depends_on));
        let Some(index) = next else {
            let stuck = stuck_names(plugins, &order);
            return Err(format!("plugins require each other in a cycle: {}", stuck.join(", ")).into());
        };
        order.push(index);
    }
    Ok(order)
}

fn is_ready(index: usize, order: &[usize], depends_on: &[Vec<usize>]) -> bool {
    if order.contains(&index) {
        return false;
    }
    depends_on.get(index).is_some_and(|deps| deps.iter().all(|dep| order.contains(dep)))
}

fn stuck_names<'a>(plugins: PluginList<'a>, order: &[usize]) -> Vec<&'a str> {
    let mut stuck = Vec::new();
    for (index, plugin) in plugins.iter().enumerate() {
        if !order.contains(&index) {
            stuck.push(plugin.plugin_name());
        }
    }
    stuck
}
