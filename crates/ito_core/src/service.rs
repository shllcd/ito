use std::sync::Arc;

pub trait Service<C, R>: Send + Sync {
    type Response;
    type Error;

    fn call(&self, cx: &mut C, req: R) -> impl Future<Output = Result<Self::Response, Self::Error>> + Send;
}

impl<C, R, S> Service<C, R> for Arc<S>
where
    S: Service<C, R> + ?Sized,
    C: Send,
    R: Send,
{
    type Response = S::Response;
    type Error = S::Error;

    fn call(&self, cx: &mut C, req: R) -> impl Future<Output = Result<Self::Response, Self::Error>> + Send {
        (**self).call(cx, req)
    }
}

pub trait Layer<S> {
    type Output;

    fn layer(self, inner: S) -> Self::Output;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Identity;

impl<S> Layer<S> for Identity {
    type Output = S;

    fn layer(self, inner: S) -> S {
        inner
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Stack<Inner, Outer> {
    inner: Inner,
    outer: Outer,
}

impl<Inner, Outer> Stack<Inner, Outer> {
    #[must_use]
    pub const fn new(inner: Inner, outer: Outer) -> Self {
        Self { inner, outer }
    }
}

impl<S, Inner, Outer> Layer<S> for Stack<Inner, Outer>
where
    Inner: Layer<S>,
    Outer: Layer<Inner::Output>,
{
    type Output = Outer::Output;

    fn layer(self, target: S) -> Self::Output {
        self.outer.layer(self.inner.layer(target))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Pipeline<L> {
    layer: L,
}

impl Default for Pipeline<Identity> {
    fn default() -> Self {
        Self::new()
    }
}

impl Pipeline<Identity> {
    #[must_use]
    pub const fn new() -> Self {
        Self { layer: Identity }
    }
}

impl<L> Pipeline<L> {
    #[must_use]
    pub fn layer<T>(self, layer: T) -> Pipeline<Stack<T, L>> {
        Pipeline { layer: Stack::new(layer, self.layer) }
    }

    pub fn wrap<S>(self, target: S) -> L::Output
    where
        L: Layer<S>,
    {
        self.layer.layer(target)
    }
}
