import Dispatch
import WidgetKit

@_cdecl("token_monitor_rust_reload_widgets")
public func reloadTokenMonitorWidgets() {
    DispatchQueue.main.async {
        WidgetCenter.shared.reloadTimelines(ofKind: widgetKind)
    }
}
