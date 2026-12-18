//! Reception for `WatchService`: a thread that runs [`hermes_core::watch`] and calls the service
//! for the saved sign-in and the notifications. The service's process has no window.

use std::sync::Mutex;

use hermes_core::session::SavedLogin;
use hermes_core::watch::{self, Alert, Host, Kind, State};
use jni::objects::{JByteArray, JObject, JString};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JValue, JavaVM, jni_sig, jni_str};
use tokio::sync::oneshot;

/// Ends the thread that receives now.
static STOP: Mutex<Option<oneshot::Sender<()>>> = Mutex::new(None);

struct Service {
    vm: JavaVM,
    service: Global<JObject<'static>>,
}

impl Service {
    /// Runs `call` with the service, on this thread attached to the Java VM.
    fn with<T>(
        &self,
        call: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>,
    ) -> Option<T> {
        self.vm
            .attach_current_thread(|env| call(env, self.service.as_ref()))
            .map_err(|error| log::warn!("jni: {error}"))
            .ok()
    }
}

impl Host for Service {
    fn login(&self) -> Option<SavedLogin> {
        let data = self.with(|env, service| {
            let result = env
                .call_method(service, jni_str!("login"), jni_sig!("()[B"), &[])?
                .l()?;
            if result.is_null() {
                return Ok(None);
            }
            let result = env.cast_local::<JByteArray>(result)?;
            env.convert_byte_array(&result).map(Some)
        });
        SavedLogin::from_bytes(&data.flatten()?)
    }

    fn keep(&self, login: &SavedLogin) {
        // Only over the same account's sign-in: after signing out, nothing is written back.
        let current = self.login();
        if !current.is_some_and(|c| {
            c.origin == login.origin && c.user == login.user && !c.cookies.is_empty()
        }) {
            return;
        }
        let data = login.to_bytes();
        self.with(|env, service| {
            let data = env.byte_array_from_slice(&data)?;
            env.call_method(
                service,
                jni_str!("keep"),
                jni_sig!("([B)V"),
                &[JValue::Object(&data)],
            )?;
            Ok(())
        });
    }

    fn alert(&self, alert: &Alert) {
        let kind = match alert.kind {
            Kind::Reply => 0,
            Kind::Failed => 1,
            Kind::Question => 2,
            Kind::Approval => 3,
        };
        self.with(|env, service| {
            let session = env.new_string(&alert.session)?;
            let title = env.new_string(&alert.title)?;
            let body = env.new_string(&alert.body)?;
            let args = [
                JValue::Int(kind),
                JValue::Object(&session),
                JValue::Object(&title),
                JValue::Object(&body),
            ];
            let signature = jni_sig!("(ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V");
            env.call_method(service, jni_str!("alert"), signature, &args)?;
            Ok(())
        });
    }

    fn cancel(&self, session: &str) {
        self.with(|env, service| {
            let session = env.new_string(session)?;
            env.call_method(
                service,
                jni_str!("cancelAlert"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&session)],
            )?;
            Ok(())
        });
    }

    fn state(&self, state: State) {
        let state = match state {
            State::Connecting => 0,
            State::Watching => 1,
            State::Retrying => 2,
            State::SignIn => 3,
        };
        self.with(|env, service| {
            env.call_method(
                service,
                jni_str!("state"),
                jni_sig!("(I)V"),
                &[JValue::Int(state)],
            )?;
            Ok(())
        });
    }

    fn recall(&self) -> Option<String> {
        self.with(|env, service| {
            let result = env
                .call_method(
                    service,
                    jni_str!("recall"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if result.is_null() {
                return Ok(None);
            }
            env.cast_local::<JString>(result)?
                .try_to_string(env)
                .map(Some)
        })
        .flatten()
    }

    fn profile_choice(&self) -> Option<String> {
        self.with(|env, service| {
            let result = env
                .call_method(
                    service,
                    jni_str!("profile"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if result.is_null() {
                return Ok(None);
            }
            env.cast_local::<JString>(result)?
                .try_to_string(env)
                .map(Some)
        })
        .flatten()
    }

    fn remember(&self, memory: &str) {
        self.with(|env, service| {
            let memory = env.new_string(memory)?;
            env.call_method(
                service,
                jni_str!("remember"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&memory)],
            )?;
            Ok(())
        });
    }
}

/// Ends the thread that receives, if one does.
fn stop() {
    if let Ok(mut stop) = STOP.lock() {
        if let Some(stop) = stop.take() {
            let _ = stop.send(());
        }
    }
}

fn start(service: Service) {
    stop();
    let (tx, rx) = oneshot::channel();
    if let Ok(mut slot) = STOP.lock() {
        *slot = Some(tx);
    }
    let thread = std::thread::Builder::new()
        .name("watch".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async {
                tokio::select! {
                    () = watch::run(&service) => {}
                    _ = rx => {}
                }
            });
        });
    if let Err(error) = thread {
        log::error!("watch thread: {error}");
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_WatchService_nativeStart<'caller>(
    mut env: EnvUnowned<'caller>,
    _service: JObject<'caller>,
    // `WatchService.Receiver`: what this start of the watcher calls.
    receiver: JObject<'caller>,
) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("hermes-watch"),
    );
    env.with_env(|env| -> jni::errors::Result<()> {
        let vm = env.get_java_vm()?;
        let service = env.new_global_ref(receiver)?;
        start(Service { vm, service });
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_WatchService_nativeStop<'caller>(
    _env: EnvUnowned<'caller>,
    _service: JObject<'caller>,
) {
    stop();
}
