use anyhow::Context;
use tokio::runtime::{Builder, Runtime};
use zbus::{proxy, Connection, Result};

#[proxy(
    interface = "org.freedesktop.ScreenSaver",
    default_service = "org.freedesktop.ScreenSaver",
    default_path = "/org/freedesktop/ScreenSaver"
)]
trait ScreenSaver {
    fn Inhibit(&self, application_name: String, reason_for_inhibit: String) -> Result<u32>;
    fn UnInhibit(&self, cookie: u32) -> Result<()>;
}

pub(crate) struct KeepScreenOn {
    cookie: Option<u32>,
    conn: Connection,
    rt: Runtime,
}

impl KeepScreenOn {
    pub(crate) fn new() -> Self {
        let rt = Builder::new_multi_thread()
            .worker_threads(1)
            .name("D-Bus Communication")
            .thread_name("dbus-communication")
            .enable_all()
            .build()
            .expect("Failed to create an async runtime");

        let conn = rt.block_on(async {
            Connection::session()
                .await
                .expect("Failed to connect to D-Bus")
        });

        Self {
            cookie: None,
            conn,
            rt,
        }
    }

    pub(crate) fn keep_screen_on(
        &mut self,
        enable: bool,
    ) -> std::result::Result<(), anyhow::Error> {
        self.rt.block_on(async {
            let proxy = ScreenSaverProxy::new(&self.conn)
                .await
                .expect("Failed to create a D-Bus Proxy");

            if enable {
                if self.cookie.is_none() {
                    self.cookie = Some(
                        proxy
                            .Inhibit(
                                "Keep Screen On".into(),
                                "Preventing screen from sleeping".into(),
                            )
                            .await
                            .context("Failed to inhibit screen saver")?,
                    );
                }

                Ok(())
            } else {
                if let Some(cookie) = self.cookie {
                    proxy
                        .UnInhibit(cookie)
                        .await
                        .context("Failed to uninhibit screen saver")?;
                }

                self.cookie = None;

                Ok(())
            }
        })
    }
}
