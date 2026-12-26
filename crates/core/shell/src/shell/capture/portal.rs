use super::{Inbox, stream};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use zbus::{
    Connection, Proxy,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const WINDOW: u32 = 2;
type Properties = HashMap<String, OwnedValue>;
type Result<T> = std::result::Result<T, &'static str>;

pub(super) async fn run(inbox: Arc<Inbox>, mut cancelled: oneshot::Receiver<()>) -> &'static str {
    let connection = tokio::select! {
        biased;
        _ = &mut cancelled => return "closed",
        result = tokio::time::timeout(Duration::from_secs(8), Connection::session()) => match result {
            Ok(Ok(connection)) => connection,
            _ => return "portal_unavailable",
        },
    };
    // A private connection scopes all request and session objects to this one
    // consent transaction. Closing it cancels even a request racing its reply.
    let result = tokio::select! {
        biased;
        _ = &mut cancelled => "closed",
        result = capture(&connection, inbox) => result.err().unwrap_or("closed"),
    };
    let _ = connection.close().await;
    result
}

async fn capture(connection: &Connection, inbox: Arc<Inbox>) -> Result<()> {
    let portal = Proxy::new(
        connection,
        DESTINATION,
        PATH,
        "org.freedesktop.portal.ScreenCast",
    )
    .await
    .map_err(|_| "portal_unavailable")?;
    let sources: u32 = portal
        .get_property("AvailableSourceTypes")
        .await
        .map_err(|_| "portal_unavailable")?;
    if sources & WINDOW == 0 {
        return Err("windows_unavailable");
    }
    let sender = connection
        .unique_name()
        .ok_or("portal_unavailable")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let session_path = format!("{PATH}/session/{sender}/mesh_window");
    let session = Proxy::new(
        connection,
        DESTINATION,
        session_path.as_str(),
        "org.freedesktop.portal.Session",
    )
    .await
    .map_err(|_| "portal_unavailable")?;
    let mut closed = session
        .receive_signal("Closed")
        .await
        .map_err(|_| "portal_unavailable")?;
    let mut owner = portal
        .receive_owner_changed()
        .await
        .map_err(|_| "portal_unavailable")?;
    let select = select_window(&portal, &sender, &session_path);
    let (fd, target) = tokio::select! {
        biased;
        _ = owner.next() => return Err("portal_unavailable"),
        _ = closed.next() => return Err("closed"),
        result = tokio::time::timeout(Duration::from_secs(150), select) =>
            result.map_err(|_| "selection_timeout")??,
    };
    let (_stop, quit_rx) = std::os::unix::net::UnixStream::pair().map_err(|_| "stream_failed")?;
    let worker =
        tokio::task::spawn_blocking(move || stream::run(fd.into(), target, inbox, quit_rx));
    tokio::select! {
        biased;
        _ = owner.next() => Err("portal_unavailable"),
        _ = closed.next() => Err("closed"),
        result = worker => result.map_err(|_| "stream_failed")?,
    }
}

async fn select_window(
    portal: &Proxy<'_>,
    sender: &str,
    session_path: &str,
) -> Result<(OwnedFd, stream::Target)> {
    let mut reply = request(portal, sender, None, "CreateSession").await?;
    // The portal's session_handle result uses 's' for historical reasons.
    let path = reply
        .remove("session_handle")
        .and_then(|v| String::try_from(v).ok())
        .filter(|s| s == session_path)
        .ok_or("invalid_session")?;
    let path = OwnedObjectPath::try_from(path).map_err(|_| "invalid_session")?;
    request(portal, sender, Some(&path), "SelectSources").await?;
    let mut started = request(portal, sender, Some(&path), "Start").await?;
    let streams = started
        .remove("streams")
        .and_then(|v| Vec::try_from(v).ok())
        .ok_or("invalid_source")?;
    let target = one_window(streams)?;
    let fd = portal
        .call(
            "OpenPipeWireRemote",
            &(&path, HashMap::<&str, Value<'_>>::new()),
        )
        .await
        .map_err(|_| "remote_unavailable")?;
    Ok((fd, target))
}

fn one_window(mut streams: Vec<(u32, Properties)>) -> Result<stream::Target> {
    if streams.len() != 1 {
        return Err("invalid_source");
    }
    let (node, props) = streams.remove(0);
    if props.get("source_type").and_then(|v| u32::try_from(v).ok()) != Some(WINDOW)
        || matches!(node, 0 | u32::MAX)
    {
        return Err("invalid_source");
    }
    match props.get("pipewire-serial") {
        Some(value) => u64::try_from(value)
            .ok()
            .filter(|serial| *serial != 0)
            .map(stream::Target::Serial)
            .ok_or("invalid_source"),
        None => Ok(stream::Target::Node(node)),
    }
}

async fn request(
    portal: &Proxy<'_>,
    sender: &str,
    session: Option<&OwnedObjectPath>,
    method: &'static str,
) -> Result<Properties> {
    let path = format!("{PATH}/request/{sender}/{method}");
    // Subscribe before calling. A dismissed picker can respond before the
    // method reply is delivered.
    let proxy = Proxy::new(
        portal.connection(),
        DESTINATION,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    .map_err(|_| "portal_unavailable")?;
    let mut response = proxy
        .receive_signal("Response")
        .await
        .map_err(|_| "portal_unavailable")?;
    let mut options = HashMap::from([("handle_token", Value::from(method))]);
    let returned: OwnedObjectPath = match session {
        None => {
            options.insert("session_handle_token", Value::from("mesh_window"));
            portal.call(method, &(options,)).await
        }
        Some(session) if method == "SelectSources" => {
            options.insert("types", Value::from(WINDOW));
            options.insert("multiple", Value::from(false));
            // persist_mode defaults to 0, including on portals predating v4.
            portal.call(method, &(session, options)).await
        }
        Some(session) => portal.call(method, &(session, "", options)).await,
    }
    .map_err(|_| "request_failed")?;
    if returned.as_str() != path {
        return Err("invalid_request");
    }
    let message = response.next().await.ok_or("portal_unavailable")?;
    let (status, data): (u32, Properties) = message
        .body()
        .deserialize()
        .map_err(|_| "invalid_response")?;
    match status {
        0 => Ok(data),
        1 => Err("cancelled"),
        _ => Err("denied"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stream::Target;

    #[test]
    fn only_a_single_explicit_window_stream_is_accepted() {
        let source = |kind: u32| (42, Properties::from([("source_type".into(), kind.into())]));
        assert_eq!(one_window(vec![source(WINDOW)]), Ok(Target::Node(42)));
        for streams in [
            vec![],
            vec![source(1)],
            vec![source(3)],
            vec![source(4)],
            vec![(42, Properties::new())],
            vec![source(WINDOW), source(WINDOW)],
            vec![(u32::MAX, source(WINDOW).1)],
        ] {
            assert_eq!(one_window(streams), Err("invalid_source"));
        }
        let mut window = source(WINDOW);
        window.1.insert("pipewire-serial".into(), 98_u64.into());
        assert_eq!(one_window(vec![window]), Ok(Target::Serial(98)));
    }
}

#[cfg(test)]
mod wire {
    use super::*;
    use crate::shell::tests::bus::Daemon;
    use zbus::message::Header;
    use zbus::zvariant::Str;

    struct Portal {
        sources: u32,
        status: u32,
        source: u32,
    }

    fn sender(header: &Header<'_>) -> String {
        header
            .sender()
            .unwrap()
            .as_str()
            .trim_start_matches(':')
            .replace('.', "_")
    }

    async fn reply(
        connection: &Connection,
        header: &Header<'_>,
        options: Properties,
        status: u32,
        data: Properties,
    ) -> OwnedObjectPath {
        let token = <&str>::try_from(&options["handle_token"]).unwrap();
        let path = OwnedObjectPath::try_from(format!("{PATH}/request/{}/{token}", sender(header)))
            .unwrap();
        connection
            .emit_signal(
                header.sender().cloned(),
                &path,
                "org.freedesktop.portal.Request",
                "Response",
                &(status, data),
            )
            .await
            .unwrap();
        path
    }

    #[zbus::interface(name = "org.freedesktop.portal.ScreenCast")]
    impl Portal {
        #[zbus(property)]
        fn available_source_types(&self) -> u32 {
            self.sources
        }

        async fn create_session(
            &self,
            #[zbus(connection)] bus: &Connection,
            #[zbus(header)] header: Header<'_>,
            options: Properties,
        ) -> OwnedObjectPath {
            let token = <&str>::try_from(&options["session_handle_token"]).unwrap();
            let path = Str::from(format!("{PATH}/session/{}/{token}", sender(&header)));
            reply(
                bus,
                &header,
                options,
                0,
                Properties::from([("session_handle".into(), path.into())]),
            )
            .await
        }

        async fn select_sources(
            &self,
            #[zbus(connection)] bus: &Connection,
            #[zbus(header)] header: Header<'_>,
            _session: OwnedObjectPath,
            options: Properties,
        ) -> OwnedObjectPath {
            assert_eq!(u32::try_from(&options["types"]).unwrap(), WINDOW);
            assert!(!bool::try_from(&options["multiple"]).unwrap());
            assert!(!options.contains_key("restore_token"));
            assert!(!options.contains_key("persist_mode"));
            reply(bus, &header, options, 0, Properties::new()).await
        }

        async fn start(
            &self,
            #[zbus(connection)] bus: &Connection,
            #[zbus(header)] header: Header<'_>,
            _session: OwnedObjectPath,
            _parent: &str,
            options: Properties,
        ) -> OwnedObjectPath {
            let props = Properties::from([("source_type".into(), self.source.into())]);
            let streams = Value::from(vec![(8u32, props)]);
            let data =
                Properties::from([("streams".into(), OwnedValue::try_from(streams).unwrap())]);
            reply(bus, &header, options, self.status, data).await
        }
    }

    #[tokio::test]
    async fn private_portal_receives_only_single_window_requests_and_handles_early_signals() {
        for (sources, status, source, expected) in [
            (1, 0, 1, "windows_unavailable"),
            (3, 1, 2, "cancelled"),
            (3, 2, 2, "denied"),
            (3, 0, 1, "invalid_source"),
            (3, 0, 2, "remote_unavailable"),
        ] {
            let daemon = Daemon::start();
            let bus = daemon.connect().await;
            bus.object_server()
                .at(
                    PATH,
                    Portal {
                        sources,
                        status,
                        source,
                    },
                )
                .await
                .unwrap();
            bus.request_name(DESTINATION).await.unwrap();
            let client = daemon.connect().await;
            let inbox = Arc::new(Inbox {
                #[cfg(feature = "gpu")]
                importer: None,
                wake: crate::shell::WakeHandle::testing(),
                pending: Default::default(),
            });
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(3), capture(&client, inbox))
                    .await
                    .unwrap(),
                Err(expected)
            );
        }
    }
}
