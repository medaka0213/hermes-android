//! The Gateway connection ([`hermes_core::gateway`]) as an iced subscription, with reply bodies
//! parsed into iced Markdown on the connection's task.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use iced::Subscription;
use iced::futures::channel::mpsc;
use iced::widget::markdown;

use hermes_core::gateway;
use hermes_core::net::{Auth, Endpoint};

pub use hermes_core::gateway::{Decode, Handle};

/// A reply body as the thread draws it.
pub type Markdown = Vec<markdown::Item>;
pub type Page = hermes_core::transcript::Page<Markdown>;
pub type Reply = gateway::Reply<Markdown>;
pub type Event = gateway::Event<Markdown>;

/// What drives the subscription. A new generation opens a new connection.
#[derive(Clone)]
pub struct Connection {
    pub generation: u64,
    pub endpoint: Endpoint,
    /// Taken (and so forgotten) by the connection that uses it.
    pub auth: Arc<Mutex<Option<Auth>>>,
}

impl Hash for Connection {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.generation.hash(state);
        self.endpoint.hash(state);
    }
}

pub fn subscription(connection: Connection) -> Subscription<Event> {
    Subscription::run_with(connection, run)
}

fn parse(text: &str) -> Markdown {
    // A `MEDIA:` line is shown as the image's name; a button under the reply opens it.
    markdown::parse(&hermes_core::transcript::without_media(text)).collect()
}

fn run(connection: &Connection) -> impl iced::futures::Stream<Item = Event> + use<> {
    let connection = connection.clone();
    iced::stream::channel(32, async move |mut out: mpsc::Sender<Event>| {
        let auth = connection.auth.lock().ok().and_then(|mut slot| slot.take());
        gateway::serve(&connection.endpoint, auth, &mut out, parse).await;
    })
}
