//! A stand-in for the parts of Tauri that the shared modules in `src-tauri/src`
//! use (state, events, the async runtime, command attributes), so the native
//! build compiles those modules unchanged. Commands become plain functions.

use std::any::Any;
use std::path::PathBuf;
use std::sync::OnceLock;

pub use tauri_macros_shim::command;

static STATE: OnceLock<Box<dyn Any + Send + Sync>> = OnceLock::new();
type EmitFn = Box<dyn Fn(&str, serde_json::Value) + Send + Sync>;
static EMIT: OnceLock<EmitFn> = OnceLock::new();

/// Sets the app state once; `AppHandle::state` and `State` hand it out.
pub fn manage<T: Send + Sync + 'static>(state: T) -> &'static T {
    let _ = STATE.set(Box::new(state));
    STATE.get().unwrap().downcast_ref::<T>().expect("state type")
}

/// Where events (`app.emit`) go.
pub fn on_event(f: impl Fn(&str, serde_json::Value) + Send + Sync + 'static) {
    let _ = EMIT.set(Box::new(f));
}

pub trait Manager {
    fn state<T: Send + Sync + 'static>(&self) -> State<'static, T>;
    fn path(&self) -> PathResolver;
}

pub trait Emitter {
    fn emit<S: serde::Serialize>(&self, event: &str, payload: S) -> Result<(), String>;
}

#[derive(Clone, Copy, Default)]
pub struct AppHandle;

static VERSION: OnceLock<String> = OnceLock::new();

/// The app's version, for `app.package_info()`.
pub fn set_version(v: &str) {
    let _ = VERSION.set(v.to_string());
}

pub struct PackageInfo {
    pub version: String,
}

impl AppHandle {
    pub fn package_info(&self) -> PackageInfo {
        PackageInfo { version: VERSION.get().cloned().unwrap_or_default() }
    }
}

pub struct PathResolver;

impl PathResolver {
    /// Resources sit next to the program.
    pub fn resource_dir(&self) -> Result<PathBuf, String> {
        std::env::current_exe().map_err(|e| e.to_string()).map(|p| p.parent().map(PathBuf::from).unwrap_or_default())
    }
}

impl Manager for AppHandle {
    fn state<T: Send + Sync + 'static>(&self) -> State<'static, T> {
        State(STATE.get().expect("state not set").downcast_ref::<T>().expect("state type"))
    }
    fn path(&self) -> PathResolver {
        PathResolver
    }
}

impl Emitter for AppHandle {
    fn emit<S: serde::Serialize>(&self, event: &str, payload: S) -> Result<(), String> {
        if let Some(f) = EMIT.get() {
            f(event, serde_json::to_value(payload).map_err(|e| e.to_string())?);
        }
        Ok(())
    }
}

pub struct State<'a, T: 'static>(pub &'a T);

impl<T> std::ops::Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}

impl<'a, T> State<'a, T> {
    pub fn inner(&self) -> &'a T {
        self.0
    }
}

impl<T> Clone for State<'_, T> {
    fn clone(&self) -> Self {
        State(self.0)
    }
}
impl<T> Copy for State<'_, T> {}

pub mod async_runtime {
    use std::future::Future;
    use std::sync::OnceLock;
    pub use tokio::task::JoinHandle;

    pub fn runtime() -> &'static tokio::runtime::Runtime {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_name("async").build().expect("runtime"))
    }

    pub fn spawn<F>(f: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        runtime().spawn(f)
    }

    pub fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        runtime().spawn_blocking(f)
    }

    pub fn block_on<F: Future>(f: F) -> F::Output {
        runtime().block_on(f)
    }
}

pub mod ipc {
    use std::collections::HashMap;

    /// Raw bytes returned by a command.
    pub struct Response(pub Vec<u8>);

    impl Response {
        pub fn new(bytes: Vec<u8>) -> Self {
            Response(bytes)
        }
    }

    pub enum InvokeBody {
        Json(serde_json::Value),
        Raw(Vec<u8>),
    }

    pub struct HeaderValue(pub String);

    impl HeaderValue {
        pub fn to_str(&self) -> Result<&str, ()> {
            Ok(&self.0)
        }
    }

    pub struct Headers(pub HashMap<String, HeaderValue>);

    impl Headers {
        pub fn get(&self, k: &str) -> Option<&HeaderValue> {
            self.0.get(k)
        }
    }

    /// A command call with a raw body and headers (how pages send pixels).
    pub struct Request<'a> {
        pub headers: Headers,
        pub body: InvokeBody,
        pub _p: std::marker::PhantomData<&'a ()>,
    }

    impl<'a> Request<'a> {
        pub fn new(headers: &[(&str, String)], body: Vec<u8>) -> Self {
            Request { headers: Headers(headers.iter().map(|(k, v)| (k.to_string(), HeaderValue(v.clone()))).collect()), body: InvokeBody::Raw(body), _p: Default::default() }
        }
        pub fn headers(&self) -> &Headers {
            &self.headers
        }
        pub fn body(&self) -> &InvokeBody {
            &self.body
        }
    }
}
