use std::{cell::Cell, collections::HashMap, ffi::OsStr, io::Cursor, rc::Rc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use cairo::ImageSurface;
use gtk::{gio, glib, prelude::*};

use crate::{APP_ID, geometry::Rect};

const SCREENCAST: &str = "org.gnome.Mutter.ScreenCast";
const SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const STREAM: &str = "org.gnome.Mutter.ScreenCast.Stream";

type Options = HashMap<String, glib::Variant>;
type Permissions = HashMap<String, Vec<String>>;

pub(super) fn has_screenshot_permission() -> Result<bool> {
    const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let reply = bus.call_sync(
        Some(STORE),
        "/org/freedesktop/impl/portal/PermissionStore",
        STORE,
        "Lookup",
        Some(&("screenshot", "screenshot").to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        3_000,
        gio::Cancellable::NONE,
    );
    let reply = match reply {
        Ok(reply) => reply,
        Err(error)
            if gio::DBusError::remote_error(&error).as_deref()
                == Some("org.freedesktop.portal.Error.NotFound") =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error).context("Не удалось проверить разрешение на снимки"),
    };
    let (permissions, _) = reply
        .get::<(Permissions, glib::Variant)>()
        .context("Хранилище разрешений вернуло некорректный ответ")?;
    match permissions
        .get(APP_ID)
        .and_then(|values| values.first())
        .map(String::as_str)
    {
        Some("yes") => Ok(true),
        Some("no") => bail!(
            "GNOME запретил MaxShot делать снимки. Разрешение можно изменить в настройках приложений GNOME."
        ),
        _ => Ok(false),
    }
}

pub(super) fn capture(bounds: Rect) -> Result<ImageSurface> {
    // Mutter ties the recording to this peer. Closing it also cleans up failed requests.
    let bus = super::new_session_bus()?;
    let result = (|| {
        let session = path_from_reply(
            call(
                &bus,
                "/org/gnome/Mutter/ScreenCast",
                SCREENCAST,
                "CreateSession",
                Some(&(Options::new(),).to_variant()),
            )
            .context("Не удалось создать поток захвата Mutter")?,
        )?;
        let frame = capture_session(&bus, &session, bounds);
        let _ = call(&bus, &session, SESSION, "Stop", None);
        frame
    })();
    let _ = bus.close_sync(gio::Cancellable::NONE);
    result
}

fn capture_session(bus: &gio::DBusConnection, session: &str, bounds: Rect) -> Result<ImageSurface> {
    let options = Options::from([("cursor-mode".into(), 0_u32.to_variant())]);
    let stream = path_from_reply(
        call(
            bus,
            session,
            SESSION,
            "RecordArea",
            Some(
                &(
                    bounds.x as i32,
                    bounds.y as i32,
                    bounds.w as i32,
                    bounds.h as i32,
                    options,
                )
                    .to_variant(),
            ),
        )
        .context("Mutter не смог захватить весь рабочий стол")?,
    )?;

    let loop_ = glib::MainLoop::new(None, false);
    let node = Rc::new(Cell::new(None));
    let subscription = bus.subscribe_to_signal(
        Some(SCREENCAST),
        Some(STREAM),
        Some("PipeWireStreamAdded"),
        Some(&stream),
        None,
        gio::DBusSignalFlags::NONE,
        {
            let loop_ = loop_.clone();
            let node = node.clone();
            move |signal| {
                if let Some((id,)) = signal.parameters.get::<(u32,)>() {
                    node.set(Some(id));
                    loop_.quit();
                }
            }
        },
    );
    call(bus, session, SESSION, "Start", None).context("Mutter не запустил захват")?;
    let timer = glib::timeout_add_local_once(Duration::from_secs(4), {
        let loop_ = loop_.clone();
        move || loop_.quit()
    });
    loop_.run();
    drop(subscription);
    let node = node.get().context("Mutter не передал поток PipeWire")?;
    timer.remove();
    read_frame(node)
}

fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    args: Option<&glib::Variant>,
) -> Result<glib::Variant, glib::Error> {
    bus.call_sync(
        Some(SCREENCAST),
        path,
        interface,
        method,
        args,
        None,
        gio::DBusCallFlags::NONE,
        3_000,
        gio::Cancellable::NONE,
    )
}

fn path_from_reply(reply: glib::Variant) -> Result<glib::variant::ObjectPath> {
    let (path,) = reply
        .get::<(glib::variant::ObjectPath,)>()
        .context("Mutter не вернул путь потока")?;
    Ok(path)
}

fn read_frame(node: u32) -> Result<ImageSurface> {
    let path = format!("path={node}");
    let args = [
        "gst-launch-1.0",
        "-q",
        "pipewiresrc",
        path.as_str(),
        "num-buffers=1",
        "!",
        "videoconvert",
        "!",
        "pngenc",
        "snapshot=true",
        "compression-level=2",
        "!",
        "fdsink",
        "fd=1",
    ]
    .map(OsStr::new);
    let process = gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    )
    .context("Для захвата без вспышки нужен GStreamer с плагином PipeWire")?;
    let timed_out = Rc::new(Cell::new(false));
    let timer = glib::timeout_add_local_once(Duration::from_secs(4), {
        let process = process.clone();
        let timed_out = timed_out.clone();
        move || {
            timed_out.set(true);
            process.force_exit();
        }
    });
    let response = glib::MainContext::default().block_on(process.communicate_future(None));
    if !timed_out.get() {
        timer.remove();
    }
    ensure!(
        !timed_out.get(),
        "PipeWire не передал первый кадр за 4 секунды"
    );
    let (png, stderr) = response.context("Не удалось получить кадр из PipeWire")?;
    if !process.is_successful() {
        let stderr = String::from_utf8_lossy(stderr.as_deref().unwrap_or_default());
        bail!("Сбой захвата через GStreamer: {}", stderr.trim());
    }
    let png = png.context("GStreamer не вернул кадр")?;
    ImageSurface::create_from_png(&mut Cursor::new(png))
        .context("Не удалось прочитать PNG из PipeWire")
}
