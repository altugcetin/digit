//! Optional programs shared by the shell and companion apps.

pub struct Need {
    pub program: &'static str,
    pub name: &'static str,
    pub store_query: &'static str,
}

pub const OPENRGB: Need = Need { program: "openrgb", name: "OpenRGB", store_query: "openrgb" };

pub const GPU_SCREEN_RECORDER: Need = Need {
    program: "gpu-screen-recorder",
    name: "GPU Screen Recorder",
    store_query: "gpu-screen-recorder",
};

/// What to say when `service`, on the bus from a package of that name, isn't there.
pub fn absent(service: &str) -> String { format!("{service} isn't installed") }

/// Why a call to `service` failed. D-Bus only says that it can't start a name it doesn't know.
pub fn said(e: zbus::Error, service: &str) -> String {
    if unknown(&e) { absent(service) } else { e.to_string() }
}

/// Whether D-Bus knows no such service: nothing has the name, and nothing installed can start it.
pub fn unknown(e: &zbus::Error) -> bool {
    const NAME: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
    match e {
        zbus::Error::MethodError(name, ..) => name.as_str() == NAME,
        zbus::Error::FDO(e) => matches!(**e, zbus::fdo::Error::ServiceUnknown(_)),
        _ => false,
    }
}

pub fn present(need: &Need) -> bool {
    gtk::glib::find_program_in_path(need.program).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_service_is_named_and_other_errors_are_kept() {
        let unknown = zbus::Error::from(zbus::fdo::Error::ServiceUnknown("The name is not activatable".into()));
        assert_eq!(said(unknown, "fwupd"), "fwupd isn't installed");
        let denied = said(zbus::Error::from(zbus::fdo::Error::AccessDenied("not for you".into())), "fwupd");
        assert!(denied.contains("not for you"), "{denied}");
        // As it comes from the bus itself.
        gtk::glib::MainContext::new().block_on(async {
            let Ok(conn) = zbus::Connection::session().await else { return };
            let gone = zbus::Proxy::new(&conn, "dev.digit.NotInstalled", "/", "dev.digit.NotInstalled").await.unwrap();
            assert_eq!(said(gone.call_method("Ask", &()).await.unwrap_err(), "fwupd"), "fwupd isn't installed");
        });
    }
}
