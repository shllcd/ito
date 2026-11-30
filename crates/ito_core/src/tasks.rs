use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, mpsc};
use tokio::task::{Id, JoinError, JoinHandle, JoinSet};
use tokio::time::MissedTickBehavior;

use crate::shutdown::Shutdown;
use crate::{BoxError, BoxFuture};

struct Job {
    name: &'static str,
    run: BoxFuture<'static, Result<(), BoxError>>,
}

#[derive(Clone)]
pub struct Tasks(Arc<Inner>);

struct Inner {
    jobs: mpsc::UnboundedSender<Job>,
    queued: Mutex<Option<mpsc::UnboundedReceiver<Job>>>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    closing: Shutdown,
}

impl Tasks {
    pub(crate) fn new() -> Self {
        let (jobs, rx) = mpsc::unbounded_channel();
        let queued = Mutex::new(Some(rx));
        let supervisor = Mutex::new(None);
        let closing = Shutdown::default();
        Self(Arc::new(Inner { jobs, queued, supervisor, closing }))
    }

    pub fn spawn<F>(&self, name: &'static str, task: F)
    where
        F: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let job = Job { name, run: Box::pin(task) };
        if self.0.jobs.send(job).is_err() {
            tracing::warn!(task = name, "background task refused: application is stopping");
        }
    }

    pub fn every<F, Fut>(&self, name: &'static str, period: Duration, run: F) -> Wake
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let wake = Wake(Arc::new(Notify::new()));
        let cfg = Periodic { name, period, woken: wake.clone(), closing: self.0.closing.clone() };
        self.spawn(name, run_periodic(cfg, run));
        wake
    }

    pub(crate) fn start(&self, grace: Duration) {
        let Some(jobs) = self.0.queued.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
        let supervisor = tokio::spawn(supervise(jobs, self.0.closing.clone(), grace));
        *self.0.supervisor.lock().unwrap_or_else(PoisonError::into_inner) = Some(supervisor);
    }

    pub(crate) async fn drain(&self) {
        self.0.closing.trigger();
        let supervisor = self.0.supervisor.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(supervisor) = supervisor
            && let Err(error) = supervisor.await
        {
            tracing::error!(%error, "background task supervisor failed");
        }
    }
}

#[derive(Clone)]
pub struct Wake(Arc<Notify>);

impl Wake {
    pub fn wake(&self) {
        self.0.notify_one();
    }
}

struct Periodic {
    name: &'static str,
    period: Duration,
    woken: Wake,
    closing: Shutdown,
}

async fn run_periodic<F, Fut>(cfg: Periodic, run: F) -> Result<(), BoxError>
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
{
    let mut ticks = tokio::time::interval(cfg.period.max(Duration::from_millis(1)));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = cfg.closing.wait() => return Ok(()),
            _ = ticks.tick() => {}
            () = cfg.woken.0.notified() => {}
        }
        if let Err(error) = run().await {
            tracing::warn!(task = cfg.name, %error, "background run failed");
        }
    }
}

async fn supervise(mut jobs: mpsc::UnboundedReceiver<Job>, closing: Shutdown, grace: Duration) {
    let mut running = JoinSet::new();
    let mut names = HashMap::new();
    loop {
        tokio::select! {
            () = closing.wait() => break,
            Some(job) = jobs.recv() => launch(&mut running, &mut names, job),
            Some(done) = running.join_next_with_id() => finished(&mut names, done),
        }
    }
    jobs.close();
    while let Ok(job) = jobs.try_recv() {
        launch(&mut running, &mut names, job);
    }
    let drained = tokio::time::timeout(grace, async {
        while let Some(done) = running.join_next_with_id().await {
            finished(&mut names, done);
        }
    })
    .await;
    if drained.is_err() {
        let active: Vec<_> = names.values().copied().collect();
        tracing::warn!(tasks = ?active, "background tasks aborted after grace period");
        running.shutdown().await;
    }
}

fn launch(running: &mut JoinSet<Result<(), BoxError>>, names: &mut HashMap<Id, &'static str>, job: Job) {
    let handle = running.spawn(job.run);
    names.insert(handle.id(), job.name);
}

fn finished(names: &mut HashMap<Id, &'static str>, done: Result<(Id, Result<(), BoxError>), JoinError>) {
    match done {
        Ok((id, Ok(()))) => drop(names.remove(&id)),
        Ok((id, Err(error))) => {
            let task = names.remove(&id).unwrap_or_default();
            tracing::warn!(task, %error, "background task failed");
        }
        Err(error) => {
            let task = names.remove(&error.id()).unwrap_or_default();
            tracing::error!(task, %error, "background task panicked");
        }
    }
}
