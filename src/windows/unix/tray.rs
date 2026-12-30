//! The tray icon on Linux: a StatusNotifierItem, which the panel of the desktop shows. The menu
//! has the same types as the `tray-icon` crate, which needs GTK here.

use super::super::surface::Rect;
use std::collections::HashMap;
use tray_icon::TrayIcon;
use zbus::zvariant::Value;

/// Panels scale the picture, so it is large enough for one of 22 points on a sharp display.
pub(super) fn icon_size() -> i32 {
    44
}

/// GNOME's panel is dark in both of its styles, and nothing tells the colour of the others.
pub(super) fn light_taskbar() -> bool {
    false
}

/// The icon's place on the screen, in physical pixels.
pub(super) fn bounds(icon: &TrayIcon) -> Option<Rect> {
    icon.rect().map(|bounds| Rect {
        x: bounds.position.x as i32,
        y: bounds.position.y as i32,
        width: bounds.size.width as i32,
        height: bounds.size.height as i32,
    })
}

/// Whether no panel has the icon, once one was asked.
pub(super) fn is_missing(icon: &TrayIcon) -> bool {
    icon.is_missing()
}

pub(super) fn notify(_icon: &TrayIcon, title: &str, text: &str, warning: bool) {
    let (title, text) = (title.to_owned(), text.to_owned());
    let _ = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            runtime.block_on(async {
                let bus = zbus::Connection::session().await.ok()?;
                let urgency = if warning { 2_u8 } else { 1 };
                let hints = HashMap::from([("urgency", Value::from(urgency))]);
                let actions: &[&str] = &[];
                let name = "org.freedesktop.Notifications";
                let path = "/org/freedesktop/Notifications";
                let icon = crate::linux::APP_ID;
                let body = (
                    super::TITLE,
                    0_u32,
                    icon,
                    title,
                    text,
                    actions,
                    hints,
                    -1_i32,
                );
                bus.call_method(Some(name), path, Some(name), "Notify", &body)
                    .await
                    .ok()
            })
        });
}

pub(super) mod tray_icon {
    use crate::linux::APP_ID;
    use ksni::{OfflineReason, Tray, TrayMethods};
    use menu::Menu;
    use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;
    use tokio::sync::{Notify, oneshot};

    const RETRY: Duration = Duration::from_secs(2);
    const CHECK: Duration = Duration::from_millis(500);
    const HEARTBEAT: Duration = Duration::from_secs(5);

    /// Wakes the thread of the icon after a change to it or its menu.
    static CHANGED: LazyLock<Notify> = LazyLock::new(Notify::new);
    static CHANGED_PANEL: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);
    static CLICKED: Mutex<Option<Box<dyn Fn(TrayIconEvent) + Send + Sync>>> = Mutex::new(None);

    fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Calls this when a panel takes the icon or goes away.
    pub(in crate::windows::tray) fn on_panel_change(changed: impl Fn() + Send + Sync + 'static) {
        *lock(&CHANGED_PANEL) = Some(Box::new(changed));
    }

    #[derive(Debug)]
    pub(in crate::windows::tray) struct BadIcon;

    impl std::fmt::Display for BadIcon {
        fn fmt(&self, text: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            text.write_str("The tray picture has the wrong size.")
        }
    }

    impl std::error::Error for BadIcon {}

    #[derive(Clone)]
    pub(in crate::windows::tray) struct Icon(ksni::Icon);

    impl Icon {
        pub(in crate::windows::tray) fn from_rgba(
            mut pixels: Vec<u8>,
            width: u32,
            height: u32,
        ) -> Result<Self, BadIcon> {
            if pixels.len() as u64 != u64::from(width) * u64::from(height) * 4 {
                return Err(BadIcon);
            }
            // The panels want the alpha first.
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.rotate_right(1);
            }
            Ok(Self(ksni::Icon {
                width: width as i32,
                height: height as i32,
                data: pixels,
            }))
        }
    }

    #[derive(PartialEq)]
    pub(in crate::windows::tray) enum MouseButton {
        Left,
    }

    #[derive(PartialEq)]
    pub(in crate::windows::tray) enum MouseButtonState {
        Up,
    }

    pub(in crate::windows::tray) enum TrayIconEvent {
        Click {
            button: MouseButton,
            button_state: MouseButtonState,
        },
    }

    impl TrayIconEvent {
        pub(in crate::windows::tray) fn set_event_handler<F>(handler: Option<F>)
        where
            F: Fn(Self) + Send + Sync + 'static,
        {
            *lock(&CLICKED) = handler.map(|handler| Box::new(handler) as _);
        }
    }

    #[derive(Default)]
    struct Shown {
        icon: Option<Icon>,
        tooltip: String,
        menu: Menu,
        visible: bool,
        /// Whether a panel has the icon now, once one was asked.
        registered: Option<bool>,
    }

    #[derive(Default)]
    pub(in crate::windows::tray) struct TrayIconBuilder(Shown);

    impl TrayIconBuilder {
        pub(in crate::windows::tray) fn new() -> Self {
            Self(Shown {
                visible: true,
                ..Shown::default()
            })
        }

        pub(in crate::windows::tray) fn with_menu(mut self, menu: Box<Menu>) -> Self {
            self.0.menu = *menu;
            self
        }

        /// The panels never open the menu on a left click when the icon has an action for it.
        pub(in crate::windows::tray) fn with_menu_on_left_click(self, _enabled: bool) -> Self {
            self
        }

        pub(in crate::windows::tray) fn with_tooltip(mut self, tooltip: &str) -> Self {
            self.0.tooltip = tooltip.to_owned();
            self
        }

        pub(in crate::windows::tray) fn with_icon(mut self, icon: Icon) -> Self {
            self.0.icon = Some(icon);
            self
        }

        pub(in crate::windows::tray) fn build(self) -> std::io::Result<TrayIcon> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let shown = Arc::new(Mutex::new(self.0));
            let item = Item(Arc::clone(&shown));
            let (stop, closing) = oneshot::channel();
            let worker = thread::Builder::new()
                .name("status notifier".into())
                .spawn(move || runtime.block_on(run(item, closing)))?;
            Ok(TrayIcon {
                shown,
                stop: Some(stop),
                worker: Some(worker),
            })
        }
    }

    pub(in crate::windows::tray) struct TrayIcon {
        shown: Arc<Mutex<Shown>>,
        stop: Option<oneshot::Sender<()>>,
        worker: Option<JoinHandle<()>>,
    }

    #[derive(Default)]
    pub(in crate::windows::tray) struct Position {
        pub(in crate::windows::tray) x: f64,
        pub(in crate::windows::tray) y: f64,
    }

    #[derive(Default)]
    pub(in crate::windows::tray) struct Size {
        pub(in crate::windows::tray) width: u32,
        pub(in crate::windows::tray) height: u32,
    }

    #[derive(Default)]
    pub(in crate::windows::tray) struct Rect {
        pub(in crate::windows::tray) position: Position,
        pub(in crate::windows::tray) size: Size,
    }

    impl TrayIcon {
        fn change(&self, change: impl FnOnce(&mut Shown)) {
            change(&mut lock(&self.shown));
            CHANGED.notify_one();
        }

        pub(in crate::windows::tray) fn set_visible(&self, visible: bool) -> std::io::Result<()> {
            self.change(|shown| shown.visible = visible);
            Ok(())
        }

        pub(in crate::windows::tray) fn set_icon(&self, icon: Option<Icon>) -> std::io::Result<()> {
            self.change(|shown| shown.icon = icon);
            Ok(())
        }

        pub(in crate::windows::tray) fn set_menu(&self, menu: Option<Box<Menu>>) {
            self.change(|shown| shown.menu = menu.map(|menu| *menu).unwrap_or_default());
        }

        pub(in crate::windows::tray) fn set_tooltip(
            &self,
            tooltip: Option<String>,
        ) -> std::io::Result<()> {
            self.change(|shown| shown.tooltip = tooltip.unwrap_or_default());
            Ok(())
        }

        pub(super) fn is_missing(&self) -> bool {
            lock(&self.shown).registered == Some(false)
        }

        /// No panel tells where the icon is, only that it has it.
        pub(in crate::windows::tray) fn rect(&self) -> Option<Rect> {
            (lock(&self.shown).registered == Some(true)).then(Rect::default)
        }
    }

    impl Drop for TrayIcon {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[derive(Clone)]
    struct Item(Arc<Mutex<Shown>>);

    impl Item {
        /// Keeps whether a panel has the icon, and lets the window follow a change.
        fn registered(&self, now: bool) {
            let before = lock(&self.0).registered.replace(now);
            if before != Some(now)
                && let Some(changed) = &*lock(&CHANGED_PANEL)
            {
                changed();
            }
        }
    }

    impl Tray for Item {
        fn id(&self) -> String {
            APP_ID.into()
        }

        fn title(&self) -> String {
            crate::windows::TITLE.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let icon = lock(&self.0).icon.clone();
            icon.into_iter().map(|icon| icon.0).collect()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            let tooltip = lock(&self.0).tooltip.clone();
            let (title, description) = tooltip.split_once('\n').unwrap_or((&tooltip, ""));
            ksni::ToolTip {
                title: title.into(),
                description: description.into(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            if let Some(clicked) = &*lock(&CLICKED) {
                clicked(TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                });
            }
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let menu = lock(&self.0).menu.clone();
            menu.entries()
        }

        fn watcher_offline(&self, _reason: OfflineReason) -> bool {
            self.registered(false);
            false
        }
    }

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

    /// Keeps the icon in the panel for as long as it should be seen.
    async fn run(item: Item, mut closing: oneshot::Receiver<()>) {
        loop {
            while !lock(&item.0).visible {
                tokio::select! {
                    biased;
                    _ = &mut closing => return,
                    () = CHANGED.notified() => {}
                }
            }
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
                item.registered(!handle.is_closed() && host_available(&connection).await);
                loop {
                    let ended = tokio::select! {
                        biased;
                        _ = &mut closing => true,
                        () = CHANGED.notified() => {
                            handle.update(|_| {}).await;
                            false
                        }
                        () = tokio::time::sleep(HEARTBEAT) => false,
                    };
                    if ended {
                        let _ = tokio::time::timeout(CHECK, handle.shutdown()).await;
                        return;
                    }
                    let seen = host_available(&connection).await;
                    item.registered(seen);
                    if handle.is_closed() || !seen || !lock(&item.0).visible {
                        break;
                    }
                }
                item.registered(false);
                let _ = tokio::time::timeout(CHECK, handle.shutdown()).await;
            }
            item.registered(false);
            tokio::select! {
                biased;
                _ = &mut closing => return,
                () = tokio::time::sleep(RETRY) => {}
            }
        }
    }

    pub(in crate::windows::tray) mod menu {
        use super::{CHANGED, Item, lock};
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::{Arc, Mutex};

        pub(in crate::windows::tray) type Result<T> = std::io::Result<T>;

        #[derive(Clone, Debug, Default, Eq, PartialEq)]
        pub(in crate::windows::tray) struct MenuId(u32);

        type Handler = Box<dyn Fn(MenuEvent) + Send + Sync>;
        static CHOSEN: Mutex<Option<Handler>> = Mutex::new(None);

        pub(in crate::windows::tray) struct MenuEvent {
            pub(in crate::windows::tray) id: MenuId,
        }

        impl MenuEvent {
            pub(in crate::windows::tray) fn set_event_handler<F>(handler: Option<Arc<F>>)
            where
                F: Fn(Self) + Send + Sync + 'static,
            {
                *lock(&CHOSEN) =
                    handler.map(|handler| Box::new(move |event| handler(event)) as Handler);
            }
        }

        #[derive(Clone, Copy, Default, PartialEq)]
        enum Kind {
            #[default]
            Item,
            Check,
            Separator,
            Submenu,
        }

        #[derive(Default)]
        struct Entry {
            id: MenuId,
            kind: Kind,
            text: String,
            enabled: bool,
            checked: bool,
            entries: Vec<Node>,
        }

        /// One entry, shared by the menu that shows it and the code that changes it.
        #[derive(Clone, Default)]
        struct Node(Arc<Mutex<Entry>>);

        impl Node {
            fn new(kind: Kind, text: &str, enabled: bool, checked: bool) -> Self {
                static NEXT: AtomicU32 = AtomicU32::new(1);
                Self(Arc::new(Mutex::new(Entry {
                    id: MenuId(NEXT.fetch_add(1, Ordering::Relaxed)),
                    kind,
                    text: text.to_owned(),
                    enabled,
                    checked,
                    entries: Vec::new(),
                })))
            }

            fn change(&self, change: impl FnOnce(&mut Entry)) {
                change(&mut lock(&self.0));
                CHANGED.notify_one();
            }

            fn remove(&self, item: &dyn IsMenuItem) {
                let node = item.node().0.clone();
                let other = |shown: &Node| !Arc::ptr_eq(&shown.0, &node.0);
                self.change(|entry| entry.entries.retain(other));
            }

            fn shown(&self) -> ksni::MenuItem<Item> {
                let entry = lock(&self.0);
                let id = entry.id.clone();
                // An underline marks a letter for the keyboard in these menus.
                let label = entry.text.replace('_', "__");
                let choose = move |_: &mut Item| {
                    if let Some(chosen) = &*lock(&CHOSEN) {
                        chosen(MenuEvent { id: id.clone() });
                    }
                };
                match entry.kind {
                    Kind::Separator => ksni::MenuItem::Separator,
                    Kind::Item => ksni::menu::StandardItem {
                        label,
                        enabled: entry.enabled,
                        activate: Box::new(choose),
                        ..Default::default()
                    }
                    .into(),
                    Kind::Check => ksni::menu::CheckmarkItem {
                        label,
                        enabled: entry.enabled,
                        checked: entry.checked,
                        activate: Box::new(choose),
                        ..Default::default()
                    }
                    .into(),
                    Kind::Submenu => ksni::menu::SubMenu {
                        label,
                        enabled: entry.enabled,
                        submenu: entry.entries.iter().map(Self::shown).collect(),
                        ..Default::default()
                    }
                    .into(),
                }
            }
        }

        pub(in crate::windows::tray) trait IsMenuItem {
            fn node(&self) -> &NodeRef;

            fn kind(&self) -> MenuItemKind;
        }

        /// What the trait gives out, without its inside.
        #[derive(Clone, Default)]
        pub(in crate::windows::tray) struct NodeRef(Node);

        /// The entries of the app are of the first three kinds.
        #[allow(dead_code)]
        pub(in crate::windows::tray) enum MenuItemKind {
            MenuItem(MenuItem),
            Submenu(Submenu),
            Check(CheckMenuItem),
            Predefined(PredefinedMenuItem),
            Icon(PredefinedMenuItem),
        }

        macro_rules! items {
            ($($name:ident $kind:ident)*) => {$(
                #[derive(Clone)]
                pub(in crate::windows::tray) struct $name(NodeRef);

                impl IsMenuItem for $name {
                    fn node(&self) -> &NodeRef {
                        &self.0
                    }

                    fn kind(&self) -> MenuItemKind {
                        MenuItemKind::$kind(self.clone())
                    }
                }
            )*};
        }
        items!(MenuItem MenuItem CheckMenuItem Check Submenu Submenu PredefinedMenuItem Predefined);

        impl MenuItem {
            pub(in crate::windows::tray) fn new(
                text: impl AsRef<str>,
                enabled: bool,
                _shortcut: Option<()>,
            ) -> Self {
                Self(NodeRef(Node::new(
                    Kind::Item,
                    text.as_ref(),
                    enabled,
                    false,
                )))
            }

            pub(in crate::windows::tray) fn id(&self) -> MenuId {
                lock(&self.0.0.0).id.clone()
            }

            pub(in crate::windows::tray) fn set_text(&self, text: impl AsRef<str>) {
                self.0
                    .0
                    .change(|entry| entry.text = text.as_ref().to_owned());
            }

            pub(in crate::windows::tray) fn set_enabled(&self, enabled: bool) {
                self.0.0.change(|entry| entry.enabled = enabled);
            }
        }

        impl CheckMenuItem {
            pub(in crate::windows::tray) fn new(
                text: impl AsRef<str>,
                enabled: bool,
                checked: bool,
                _shortcut: Option<()>,
            ) -> Self {
                Self(NodeRef(Node::new(
                    Kind::Check,
                    text.as_ref(),
                    enabled,
                    checked,
                )))
            }

            pub(in crate::windows::tray) fn id(&self) -> MenuId {
                lock(&self.0.0.0).id.clone()
            }

            pub(in crate::windows::tray) fn set_text(&self, text: impl AsRef<str>) {
                self.0
                    .0
                    .change(|entry| entry.text = text.as_ref().to_owned());
            }

            pub(in crate::windows::tray) fn set_enabled(&self, enabled: bool) {
                self.0.0.change(|entry| entry.enabled = enabled);
            }

            pub(in crate::windows::tray) fn is_checked(&self) -> bool {
                lock(&self.0.0.0).checked
            }

            pub(in crate::windows::tray) fn set_checked(&self, checked: bool) {
                self.0.0.change(|entry| entry.checked = checked);
            }
        }

        impl Submenu {
            pub(in crate::windows::tray) fn new(text: impl AsRef<str>, enabled: bool) -> Self {
                Self(NodeRef(Node::new(
                    Kind::Submenu,
                    text.as_ref(),
                    enabled,
                    false,
                )))
            }

            pub(in crate::windows::tray) fn set_text(&self, text: impl AsRef<str>) {
                self.0
                    .0
                    .change(|entry| entry.text = text.as_ref().to_owned());
            }

            pub(in crate::windows::tray) fn append(&self, item: &dyn IsMenuItem) -> Result<()> {
                let node = item.node().0.clone();
                self.0.0.change(|entry| entry.entries.push(node));
                Ok(())
            }

            pub(in crate::windows::tray) fn remove(&self, item: &dyn IsMenuItem) -> Result<()> {
                self.0.0.remove(item);
                Ok(())
            }
        }

        impl PredefinedMenuItem {
            pub(in crate::windows::tray) fn separator() -> Self {
                Self(NodeRef(Node::new(Kind::Separator, "", true, false)))
            }
        }

        #[derive(Clone, Default)]
        pub(in crate::windows::tray) struct Menu(NodeRef);

        impl Menu {
            pub(in crate::windows::tray) fn new() -> Self {
                Self(NodeRef(Node::new(Kind::Submenu, "", true, false)))
            }

            pub(in crate::windows::tray) fn append(&self, item: &dyn IsMenuItem) -> Result<()> {
                self.insert(item, usize::MAX)
            }

            pub(in crate::windows::tray) fn insert(
                &self,
                item: &dyn IsMenuItem,
                at: usize,
            ) -> Result<()> {
                let node = item.node().0.clone();
                self.0.0.change(|entry| {
                    let at = at.min(entry.entries.len());
                    entry.entries.insert(at, node);
                });
                Ok(())
            }

            pub(in crate::windows::tray) fn remove(&self, item: &dyn IsMenuItem) -> Result<()> {
                self.0.0.remove(item);
                Ok(())
            }

            pub(super) fn entries(&self) -> Vec<ksni::MenuItem<Item>> {
                let menu = lock(&self.0.0.0);
                menu.entries.iter().map(Node::shown).collect()
            }
        }
    }
}
