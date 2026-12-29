use crate::desktop_locale::{Text, language_of};
use crate::desktop_look::marks;
use crate::desktop_usage::TITLE;
use eframe::egui::Context;
use ksni::{Icon, OfflineReason, Tray, TrayMethods, menu::StandardItem};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::oneshot;

use super::{APP_ID, Action, Page, dispatch};

const RETRY: Duration = Duration::from_secs(2);
const CHECK: Duration = Duration::from_millis(500);
const HEARTBEAT: Duration = Duration::from_secs(1);

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait Watcher {
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::Result<bool>;
}

async fn host_available(connection: &zbus::Connection) -> bool {
    let check = async {
        WatcherProxy::builder(connection)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await?
            .is_status_notifier_host_registered()
            .await
    };
    matches!(tokio::time::timeout(CHECK, check).await, Ok(Ok(true)))
}

#[derive(Clone)]
struct Item {
    sender: Sender<Action>,
    ctx: Context,
}

impl Item {
    fn send(&self, action: Action) {
        dispatch(&self.sender, &self.ctx, action);
    }
}

impl Tray for Item {
    fn id(&self) -> String {
        APP_ID.into()
    }

    fn title(&self) -> String {
        TITLE.into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let icon = |size: u16| {
            let mut argb = marks::app_icon(size, false);
            for pixel in argb.chunks_exact_mut(4) {
                pixel.rotate_right(1);
            }
            Icon {
                width: size.into(),
                height: size.into(),
                data: argb,
            }
        };
        // The panel takes the one that fits its height and scale.
        [16, 22, 24, 32, 44, 48].map(icon).into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Action::Toggle);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let language = language_of(&self.ctx);
        let entries: [(&str, fn() -> Action); 4] = [
            (language.text(Text::Home), || Action::Open(Page::Home)),
            (language.text(Text::Dashboard), || {
                Action::Open(Page::Dashboard)
            }),
            (language.text(Text::Refresh), || Action::Refresh),
            (language.phrase("Quit"), || Action::Quit),
        ];
        entries
            .into_iter()
            .map(|(label, action)| {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |item: &mut Self| item.send(action())),
                    ..Default::default()
                }
                .into()
            })
            .collect()
    }

    fn watcher_offline(&self, _reason: OfflineReason) -> bool {
        self.send(Action::TrayReady(false));
        false
    }
}

pub(super) struct Worker {
    stop: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start(ctx: Context, sender: Sender<Action>) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, mut closing) = oneshot::channel();
        let item = Item { sender, ctx };
        let worker = thread::Builder::new()
            .name("status notifier".into())
            .spawn(move || {
                runtime.block_on(async {
                loop {
                        let register = async {
                            let connection = zbus::Connection::session().await.ok()?;
                            let handle = item.clone().spawn().await.ok()?;
                            Some((handle, connection))
                        };
                    let registration = tokio::select! {
                        biased;
                        _ = &mut closing => return,
                            registration = tokio::time::timeout(RETRY, register) => registration,
                    };
                        if let Ok(Some((handle, connection))) = registration {
                        if !handle.is_closed() {
                            item.send(Action::TrayReady(true));
                        }
                        let mut shown = language_of(&item.ctx);
                        while !handle.is_closed() {
                            tokio::select! {
                                biased;
                                _ = &mut closing => {
                                    let _ = tokio::time::timeout(CHECK, handle.shutdown()).await;
                                    return;
                                }
                                    _ = tokio::time::sleep(HEARTBEAT) => {},
                                }
                                if !host_available(&connection).await {
                                    break;
                            }
                            // An update makes the menu again.
                            let language = language_of(&item.ctx);
                            if language != shown {
                                shown = language;
                                handle.update(|_| {}).await;
                            }
                        }
                        item.send(Action::TrayReady(false));
                            let _ = tokio::time::timeout(CHECK, handle.shutdown()).await;
                    }
                    tokio::select! {
                        biased;
                        _ = &mut closing => return,
                        _ = tokio::time::sleep(RETRY) => {},
                    }
                }
            });
            })?;
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_locale::{Language, Settings};

    #[test]
    fn the_menu_follows_the_language() {
        let (root, ctx) = (tempfile::tempdir().unwrap(), Context::default());
        let mut settings = Settings::open(root.path(), &ctx, false);
        let (sender, _actions) = std::sync::mpsc::channel();
        let item = Item {
            sender,
            ctx: ctx.clone(),
        };
        let mut labels = |language| {
            assert!(settings.choose(language, &ctx));
            let entries = item.menu().into_iter().map(|entry| match entry {
                ksni::MenuItem::Standard(entry) => entry.label,
                _ => unreachable!("only plain entries"),
            });
            entries.collect::<Vec<_>>()
        };
        let english = labels(Language::English);
        assert_eq!(english, ["Home", "Dashboard", "Refresh", "Quit"]);
        let spanish = labels(Language::Spanish);
        assert_eq!(spanish, ["Inicio", "Panel", "Actualizar", "Salir"]);
    }
}
