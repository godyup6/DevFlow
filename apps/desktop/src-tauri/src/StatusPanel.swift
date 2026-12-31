import AppKit
import SwiftUI
import UserNotifications

private struct Destination: Codable, Equatable {
    let group: String
    let workflow: String
    var node: String?
    var run: String?
    var coordination = false
    var approvals: Bool?
}

private struct TaskRow: Decodable, Identifiable, Equatable {
    let id, node, name, platform, stage, event: String
    let summary, agent: String?
    let percent: Double?
    let time: TimeInterval

    var attention: Bool {
        ["review", "permission", "resume", "decision", "conflict", "manual", "blocked",
         "failed", "rejected", "expired"].contains(stage)
    }
    var needsApproval: Bool { stage == "permission" || stage == "resume" }
    var coordination: Bool { stage == "decision" || stage == "conflict" }
    var color: Color {
        if ["failed", "rejected", "conflict"].contains(stage) { return .red }
        if attention { return .orange }
        return ["queued", "waiting", "paused"].contains(stage) ? .secondary : .accentColor
    }
    var title: String {
        switch stage {
        case "review": return "待验收"
        case "permission": return "待审批"
        case "resume": return "等待恢复"
        case "assisting": return "前台协助中"
        case "diagnosing": return "正在诊断"
        case "retesting": return "正在补测"
        case "recovering": return "正在恢复"
        case "coordinating": return "等待总 Agent 恢复建议"
        case "assistance": return "等待 Agent 协助"
        case "applying": return "自动生效中"
        case "decision": return "待裁定"
        case "conflict": return "待解决冲突"
        case "failed": return "执行失败"
        case "rejected": return "已退回"
        case "expired": return "领取已过期"
        case "manual": return "待手动接手"
        case "blocked": return "已阻塞"
        case "verify": return "验收中"
        case "repair": return "返工中"
        case "waiting": return "等待子工作流"
        case "paused": return "已暂停"
        case "queued": return "排队中"
        default: return "执行中"
        }
    }
}

private struct Flow: Decodable, Identifiable, Equatable {
    struct Completion: Decodable, Equatable {
        let time: TimeInterval
        let run: String
    }
    let id, group, project, name: String
    let parent: String?
    let done, total: Int
    let tasks: [TaskRow]
    let completion: Completion?
    var destination: Destination { Destination(group: group, workflow: id) }
    func destination(for task: TaskRow) -> Destination {
        Destination(group: group, workflow: id, node: task.node, run: task.id,
                    coordination: task.coordination, approvals: task.needsApproval ? true : nil)
    }
    var notices: [Notice] {
        if let completion {
            return [Notice(id: "complete/" + completion.run, time: completion.time,
                           title: parent == nil ? "工作流已完成" : "子工作流已完成",
                           body: project + " · " + name, target: destination, complete: true)]
        }
        return tasks.filter(\.attention).map { task in
            Notice(id: task.event, time: task.time, title: task.title + " · " + name,
                   body: [project, task.name, task.platform].joined(separator: " · "),
                   target: destination(for: task), complete: false)
        }
    }
}

private struct Snapshot: Decodable {
    let flows: [Flow]
}

private struct Notice: Codable, Identifiable {
    let id: String
    let time: TimeInterval
    let title, body: String
    let target: Destination
    let complete: Bool
    var read = false

    // Older persisted destinations only identify approvals in the event ID.
    var isApproval: Bool {
        target.approvals == true || id.contains("/permission/") || id.contains("/resume/")
    }
}

private struct Journal: Codable {
    var active: Set<String> = []
    var history: [Notice] = []
    var initialized = false

    // Keep current IDs independently of the bounded history. Heartbeats and
    // repeated snapshots must never present another banner for the same event.
    mutating func merge(_ items: [Notice]) -> [Notice] {
        let known = active.union(history.map(\.id))
        let incoming = items.filter { !known.contains($0.id) }
        active = Set(items.map(\.id))
        history.removeAll { $0.isApproval && !active.contains($0.id) }
        history = Array((incoming + history).sorted { $0.time > $1.time }.prefix(100))
        defer { initialized = true }
        return initialized ? incoming : []
    }

    // Reading the first banner does not re-arm alerts for the same backlog.
    mutating func banners(for flows: [Flow]) -> [Notice] {
        let decisions = Set(flows.flatMap(\.tasks).filter(\.needsApproval).map(\.event))
        var alerted = Set(history.filter {
            active.contains($0.id) && decisions.contains($0.id)
        }.map { $0.target.workflow })
        let incoming = merge(flows.flatMap(\.notices))
        return incoming.filter { notice in
            !decisions.contains(notice.id) || alerted.insert(notice.target.workflow).inserted
        }
    }
}

private typealias Handler = @convention(c) (UnsafePointer<CChar>) -> Void

// The app icon's three layers, drawn without the tile so AppKit can tint the
// mark against the menu bar, including the selected state.
private let statusIcon: NSImage = {
    let image = NSImage(size: NSSize(width: 18, height: 18), flipped: true) { _ in
        let layers = NSBezierPath()
        layers.lineWidth = 1.6
        layers.lineJoinStyle = .round
        layers.lineCapStyle = .round
        layers.move(to: NSPoint(x: 9, y: 1.5))
        layers.line(to: NSPoint(x: 16.5, y: 5))
        layers.line(to: NSPoint(x: 9, y: 8.5))
        layers.line(to: NSPoint(x: 1.5, y: 5))
        layers.close()
        for y: CGFloat in [9, 13] {
            layers.move(to: NSPoint(x: 1.5, y: y))
            layers.line(to: NSPoint(x: 9, y: y + 3.5))
            layers.line(to: NSPoint(x: 16.5, y: y))
        }
        NSColor.black.setStroke()
        layers.stroke()
        return true
    }
    image.isTemplate = true
    return image
}()

private final class MenuPanel: NSPanel {
    var onDismiss: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override func cancelOperation(_ sender: Any?) { onDismiss?() }
    override func resignKey() {
        super.resignKey()
        guard onDismiss != nil else { return }
        // Let the status item handle its own click before reacting to the key change.
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.isKeyWindow else { return }
            self.onDismiss?()
        }
    }
}

private final class StatusController: NSObject, ObservableObject, UNUserNotificationCenterDelegate {
    @Published private(set) var flows: [Flow] = []
    @Published private(set) var journal = Journal()
    @Published private(set) var error: String?
    @Published private(set) var notificationProblem: String?
    @Published var tab = 0
    @Published var group = ""
    private let action: Handler
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private var panel: MenuPanel?
    private var localClickMonitor: Any?
    private var globalClickMonitor: Any?
    private var appearance: NSAppearance?
    private let historyKey = "DevFlow.activity.v1"
    private var center: UNUserNotificationCenter?
    private let packaged: Bool

    init(_ handler: @escaping Handler, packaged: Bool) {
        self.action = handler
        self.packaged = packaged
        super.init()
        if packaged, let data = UserDefaults.standard.data(forKey: historyKey),
           let saved = try? JSONDecoder().decode(Journal.self, from: data) {
            journal = saved
        }
        configureMenuTracking()
        if let button = item.button {
            button.image = statusIcon
            button.font = .monospacedDigitSystemFont(ofSize: 13, weight: .medium)
        }
        updateIcon()
        if packaged && Bundle.main.bundleIdentifier != nil {
            let center = UNUserNotificationCenter.current()
            self.center = center
            center.delegate = self
            checkAuthorization(request: true)
        }
    }

    private func configureMenuTracking() {
        #if compiler(>=6.4)
        if #available(macOS 27.0, *) {
            item.expandedInterfaceDelegate = self
            return
        }
        #endif
        item.button?.target = self
        item.button?.action = #selector(toggle)
        item.button?.sendAction(on: .leftMouseDown)
    }

    var pending: Int { flows.flatMap(\.tasks).filter(\.attention).count }
    var unread: Int { journal.history.filter { !$0.read }.count }
    var openFlows: [Flow] { flows.filter { !$0.tasks.isEmpty } }

    @Published private(set) var translations: [String: String] = [:]

    func text(_ source: String) -> String {
        translations[source] ?? source
    }

    // Journal entries keep the source title so old notifications follow the
    // current preference. The workflow name after the separator is user data.
    func noticeTitle(_ title: String) -> String {
        guard let separator = title.range(of: " · ") else { return text(title) }
        return text(String(title[..<separator.lowerBound])) + title[separator.lowerBound...]
    }

    func matchLanguage(_ data: Data) {
        guard let labels = try? JSONDecoder().decode([String: String].self, from: data) else { return }
        translations = labels
        panel?.title = text("DevFlow 工作流状态")
        updateIcon()
    }

    private func updateIcon() {
        guard let button = item.button else { return }
        let activeCount = openFlows.count
        let pendingCount = pending
        let unreadCount = unread
        let count = [pendingCount, activeCount, unreadCount].first { $0 > 0 }
        let title = count.map { String($0) } ?? ""
        if button.title != title {
            button.title = title
        }
        button.imagePosition = count == nil ? .imageOnly : .imageLeading
        button.toolTip = error.map(text) ?? String(format: text("DevFlow\n%d 个工作流 · %d 项待处理 · %d 条未读通知"), activeCount, pendingCount, unreadCount)
        button.setAccessibilityLabel(text("DevFlow 工作流状态"))
        button.setAccessibilityHelp(button.toolTip)
    }

    func matchAppearance(_ mode: UInt8) {
        switch mode {
        case 1: appearance = NSAppearance(named: .aqua)
        case 2: appearance = NSAppearance(named: .darkAqua)
        default: appearance = nil
        }
        panel?.appearance = appearance
    }

    private func checkAuthorization(request: Bool) {
        guard let center else { return }
        center.getNotificationSettings { [weak self] settings in
            if request && settings.authorizationStatus == .notDetermined {
                center.requestAuthorization(options: [.alert, .sound]) { _, _ in
                    DispatchQueue.main.async { self?.checkAuthorization(request: false) }
                }
                return
            }
            DispatchQueue.main.async {
                self?.notificationProblem = [.denied, .notDetermined].contains(settings.authorizationStatus)
                    ? "系统通知未开启" : nil
            }
        }
    }

    func notificationSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") {
            NSWorkspace.shared.open(url)
        }
    }

    func receive(_ data: Data) {
        guard let snapshot = try? JSONDecoder().decode(Snapshot.self, from: data) else {
            error = "暂时无法同步工作流，请刷新重试"
            updateIcon()
            return
        }
        let recovered = error != nil
        error = nil
        if !recovered && flows == snapshot.flows && journal.initialized { return }
        flows = snapshot.flows
        if !flows.contains(where: { $0.group == group }) { group = "" }
        let previous = journal.active
        let incoming = journal.banners(for: flows)
        let removed = previous.subtracting(journal.active)
        center?.removePendingNotificationRequests(withIdentifiers: Array(removed))
        center?.removeDeliveredNotifications(withIdentifiers: Array(removed))
        save()
        for notice in incoming {
            let content = UNMutableNotificationContent()
            content.title = noticeTitle(notice.title)
            content.body = notice.body
            content.sound = .default
            content.threadIdentifier = notice.target.workflow
            if let encoded = try? JSONEncoder().encode(notice.target) {
                content.userInfo = ["destination": encoded]
            }
            center?.add(UNNotificationRequest(identifier: notice.id, content: content, trigger: nil)) { [weak self] error in
                if error != nil {
                    DispatchQueue.main.async { self?.notificationProblem = "系统通知发送失败" }
                }
            }
        }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completion: @escaping (UNNotificationPresentationOptions) -> Void) {
        completion([.banner, .list, .sound])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completion: @escaping () -> Void) {
        let request = response.notification.request
        let target = (request.content.userInfo["destination"] as? Data).flatMap {
            try? JSONDecoder().decode(Destination.self, from: $0)
        }
        DispatchQueue.main.async {
            self.open(target, notice: request.identifier)
            completion()
        }
    }

    private func save() {
        if packaged, let data = try? JSONEncoder().encode(journal) {
            UserDefaults.standard.set(data, forKey: historyKey)
        }
        updateIcon()
    }

    func markRead(_ id: String? = nil, group: String = "") {
        let ids = journal.history.filter {
            !$0.read && (id == nil || $0.id == id) && (group.isEmpty || $0.target.group == group)
        }.map(\.id)
        guard !ids.isEmpty else { return }
        for i in journal.history.indices where ids.contains(journal.history[i].id) {
            journal.history[i].read = true
        }
        center?.removeDeliveredNotifications(withIdentifiers: ids)
        save()
    }

    func open(_ target: Destination? = nil, notice: String? = nil) {
        if let notice, target?.approvals == true, !journal.active.contains(notice) {
            refresh()
            return
        }
        if let notice { markRead(notice) }
        dismissPanel()
        let data = target.flatMap { try? JSONEncoder().encode($0) }
        let command = data.flatMap { String(data: $0, encoding: .utf8) } ?? "open"
        command.withCString(action)
    }
    func quit() {
        dismissPanel()
        "quit".withCString(action)
    }
    func refresh() {
        "refresh".withCString(action)
        checkAuthorization(request: false)
    }

    func dismissPanel() {
        hidePanel()
        #if compiler(>=6.4)
        if #available(macOS 27.0, *) {
            item.expandedInterfaceSession?.cancel()
        }
        #endif
    }

    private func hidePanel() {
        // Closing locally can also trigger AppKit's session-end callback.
        guard panel?.onDismiss != nil else { return }
        panel?.onDismiss = nil
        if let localClickMonitor { NSEvent.removeMonitor(localClickMonitor) }
        if let globalClickMonitor { NSEvent.removeMonitor(globalClickMonitor) }
        localClickMonitor = nil
        globalClickMonitor = nil
        NotificationCenter.default.removeObserver(self, name: NSMenu.didBeginTrackingNotification, object: nil)
        panel?.orderOut(nil)
    }

    @objc private func menuBeganTracking(_ notification: Notification) {
        // AppKit can handle menu clicks outside sendEvent. Exclude the panel's project picker.
        guard let menu = notification.object as? NSMenu, let main = NSApp.mainMenu else { return }
        if menu === main || menu.supermenu === main { dismissPanel() }
    }

    private func observeOutsideClicks(menuTracking: Bool) {
        NotificationCenter.default.addObserver(self, selector: #selector(menuBeganTracking(_:)),
                                               name: NSMenu.didBeginTrackingNotification, object: nil)
        let clicks: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown]
        localClickMonitor = NSEvent.addLocalMonitorForEvents(matching: clicks) { [weak self] event in
            guard let self, let window = event.window else { return event }
            // The status button handles its own toggle. Let panel controls and child windows work.
            if window !== self.panel && window !== self.item.button?.window && window.parent !== self.panel {
                self.dismissPanel()
            }
            return event
        }
        let openedAt = ProcessInfo.processInfo.systemUptime
        globalClickMonitor = NSEvent.addGlobalMonitorForEvents(matching: clicks) { [weak self] event in
            guard let self, event.timestamp > openedAt else { return }
            // While AppKit tracks the system-hosted item, its second press may
            // arrive only here. A shortcut-opened panel still gets the normal toggle.
            if !menuTracking && self.item.button?.window?.frame.contains(NSEvent.mouseLocation) == true { return }
            self.dismissPanel()
        }
    }

    @objc func toggle() {
        togglePanel(menuTracking: false)
    }

    private func togglePanel(menuTracking: Bool) {
        guard panel?.isVisible != true, let screen = item.button?.window?.screen ?? NSScreen.main else {
            dismissPanel()
            return
        }
        refresh()
        let frame = screen.visibleFrame
        let width = min(440, frame.width - 16)
        let height = min(554, frame.height - 24)
        let anchor = item.button?.window?.frame
        let top = frame.maxY - 8
        let center = anchor?.midX ?? frame.maxX
        let x = max(frame.minX + 8, min(center - width / 2, frame.maxX - width - 8))
        let rect = NSRect(x: x, y: top - height, width: width, height: height)
        if panel == nil {
            let window = MenuPanel(contentRect: rect, styleMask: [.borderless, .nonactivatingPanel],
                                   backing: .buffered, defer: false)
            window.isOpaque = false
            window.backgroundColor = .clear
            window.hasShadow = true
            window.level = .popUpMenu
            window.collectionBehavior = [.transient, .moveToActiveSpace, .fullScreenAuxiliary]
            window.isReleasedWhenClosed = false
            window.appearance = appearance
            window.title = text("DevFlow 工作流状态")
            window.contentView = NSHostingView(rootView: PanelContent(model: self))
            panel = window
        }
        panel?.setFrame(rect, display: true)
        panel?.onDismiss = { [weak self] in self?.dismissPanel() }
        observeOutsideClicks(menuTracking: menuTracking)
        panel?.makeKeyAndOrderFront(nil)
    }
}

#if compiler(>=6.4)
@available(macOS 27.0, *)
extension StatusController: NSStatusItemExpandedInterfaceDelegate {
    func statusItem(_ statusItem: NSStatusItem, didBegin session: NSStatusItemExpandedInterfaceSession) {
        togglePanel(menuTracking: true)
    }

    func statusItemDidEndExpandedInterfaceSession(_ statusItem: NSStatusItem, animated: Bool) {
        hidePanel()
    }
}
#endif

private var controller: StatusController?

@_cdecl("devflow_status_toggle")
func toggleStatus() {
    DispatchQueue.main.async { controller?.toggle() }
}

@_cdecl("devflow_status_language")
func setStatusLanguage(_ bytes: UnsafePointer<UInt8>, _ length: Int) {
    let data = Data(bytes: bytes, count: length)
    DispatchQueue.main.async { controller?.matchLanguage(data) }
}

@_cdecl("devflow_status_appearance")
func setStatusAppearance(_ mode: UInt8) {
    DispatchQueue.main.async { controller?.matchAppearance(mode) }
}

@_cdecl("devflow_status_install")
func install(_ handler: @escaping @convention(c) (UnsafePointer<CChar>) -> Void, _ packaged: Bool) {
    controller = StatusController(handler, packaged: packaged)
}

@_cdecl("devflow_status_snapshot")
func update(_ bytes: UnsafePointer<UInt8>, _ length: Int) {
    let data = Data(bytes: bytes, count: length)
    DispatchQueue.main.async { controller?.receive(data) }
}

private struct PanelContent: View {
    @ObservedObject var model: StatusController
    @Environment(\.colorScheme) private var scheme
    private var visible: [Flow] {
        model.openFlows.filter { model.group.isEmpty || $0.group == model.group }
    }
    private var notices: [Notice] {
        model.journal.history.filter { model.group.isEmpty || $0.target.group == model.group }
    }
    private var attention: Int { visible.flatMap(\.tasks).filter(\.attention).count }
    private var groups: [(key: String, value: String)] {
        var names: [String:String] = [:]
        for flow in model.flows { names[flow.group] = flow.project }
        for item in model.journal.history where names[item.target.group] == nil {
            names[item.target.group] = item.body.components(separatedBy: " · ").first
        }
        return names.sorted { $0.value < $1.value }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 7) {
                Image(nsImage: statusIcon)
                Text("DevFlow").font(.system(size: 15, weight: .semibold))
                Spacer()
                Button { model.refresh() } label: { Image(systemName: "arrow.clockwise") }
                    .help(model.text("刷新工作流状态"))
                Button { model.open() } label: { Label(model.text("打开主窗口"), systemImage: "arrow.up.right.square") }
                    .padding(.leading, 9)
                Button { model.dismissPanel() } label: {
                    Image(systemName: "xmark").frame(width: 22, height: 22).contentShape(Rectangle())
                }
                .help(model.text("关闭"))
                .accessibilityLabel(model.text("关闭"))
                .keyboardShortcut(.cancelAction)
            }.buttonStyle(.plain).padding(.bottom, 14)
            HStack(spacing: 4) {
                tabButton(0, model.text("工作流"), visible.count)
                tabButton(1, model.text("待处理"), attention)
                tabButton(2, model.text("通知"), notices.filter { !$0.read }.count)
            }
            HStack {
                Menu {
                    Button(model.text("全部项目组")) { model.group = "" }
                    ForEach(groups, id: \.key) { entry in
                        Button(entry.value) { model.group = entry.key }
                    }
                } label: {
                    Text(groups.first(where: { $0.key == model.group })?.value ?? model.text("全部项目组"))
                        .lineLimit(1)
                }.frame(maxWidth: 150, alignment: .leading).controlSize(.small)
                Spacer()
                if model.tab == 2 && notices.contains(where: { !$0.read }) {
                    Button(model.text("全部已读")) { model.markRead(group: model.group) }
                        .buttonStyle(.plain).foregroundStyle(Color.accentColor)
                } else if model.error == nil {
                    HStack(spacing: 5) {
                        Circle().fill(.green).frame(width: 6, height: 6)
                        Text(model.text("后台运行中"))
                    }.foregroundStyle(.secondary).font(.caption)
                }
            }.padding(.vertical, 12)
            if let error = model.error {
                Label(model.text(error), systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange).font(.caption).padding(.bottom, 8)
            }
            if model.tab == 0 {
                HStack(spacing: 0) {
                    metric(model.text("进行中工作流"), visible.filter { $0.tasks.contains(where: { !$0.attention }) }.count, .primary)
                    Divider()
                    metric(model.text("待处理节点"), attention, attention == 0 ? .primary : .orange)
                    Divider()
                    metric(model.text("今日完成工作流"), notices.filter {
                        $0.complete && Calendar.current.isDateInToday(Date(timeIntervalSince1970: $0.time))
                    }.count, .green)
                }.frame(height: 66).card().padding(.bottom, 10)
            }
            ScrollView {
                LazyVStack(spacing: 9) {
                    if model.tab == 2 {
                        if notices.isEmpty { empty("bell", model.text("暂无通知")) }
                        ForEach(notices) { item in notification(item) }
                    } else {
                        if visible.isEmpty || (model.tab == 1 && attention == 0) {
                            empty(model.tab == 0 ? "rectangle.stack" : "checkmark.circle",
                                  model.tab == 0 ? model.text("当前没有正在运行的工作流") : model.text("待处理事项已清空"))
                        }
                        ForEach(visible) { flow in
                            let tasks = flow.tasks.filter { model.tab == 0 || $0.attention }
                            if !tasks.isEmpty { flowCard(flow, tasks) }
                        }
                        if model.tab == 0, let recent = notices.first(where: { $0.complete }) {
                            HStack {
                                Text(model.text("最近完成")).fontWeight(.medium)
                                Spacer()
                                Button(model.text("查看通知")) { model.tab = 2 }.buttonStyle(.plain)
                            }.foregroundStyle(.secondary).font(.caption).padding(.top, 4)
                            notification(recent)
                        }
                    }
                }.padding(.bottom, 10)
            }.id("\(model.tab)/\(model.group)")
            Divider()
            HStack {
                if let message = model.notificationProblem {
                    Button { model.notificationSettings() } label: {
                        Label(model.text(message) + model.text(" · 设置"), systemImage: "bell.slash")
                    }
                } else {
                    Label(model.text("关闭主窗口后继续运行"), systemImage: "menubar.rectangle")
                }
                Spacer()
                Button(model.text("退出 DevFlow")) { model.quit() }
            }.font(.system(size: 12)).buttonStyle(.plain).foregroundStyle(.secondary).frame(height: 36)
        }
        .environment(\.locale, Locale(identifier: model.translations.isEmpty ? "zh-CN" : "en-US"))
        .padding(.horizontal, 14).padding(.top, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(scheme == .dark ? Color(white: 0.11) : Color(red: 0.952, green: 0.952, blue: 0.97))
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(.primary.opacity(0.19)))
    }

    private func tabButton(_ index: Int, _ title: String, _ count: Int) -> some View {
        Button { model.tab = index } label: {
            HStack(spacing: 5) {
                Text(title).fontWeight(model.tab == index ? .semibold : .regular)
                if count > 0 { Text(String(count)).monospacedDigit().font(.caption) }
            }
            .foregroundStyle(model.tab == index ? Color.primary : Color.secondary)
            .frame(maxWidth: .infinity, minHeight: 29)
            .background {
                if model.tab == index {
                    RoundedRectangle(cornerRadius: 8).fill(scheme == .dark ? Color(white: 0.27) : .white)
                        .shadow(color: .black.opacity(0.15), radius: 1.5, y: 1)
                }
            }.contentShape(Rectangle())
        }.buttonStyle(.plain)
    }

    private func metric(_ title: String, _ value: Int, _ color: Color) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(String(value)).font(.system(size: 20, weight: .semibold)).monospacedDigit().foregroundStyle(color)
        }.frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 13)
    }

    private func empty(_ symbol: String, _ title: String) -> some View {
        VStack(spacing: 11) {
            Image(systemName: symbol).font(.system(size: 27))
            Text(title)
        }.frame(maxWidth: .infinity).padding(.top, 69).foregroundStyle(.secondary)
    }

    private func flowCard(_ flow: Flow, _ tasks: [TaskRow]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { model.open(flow.destination) } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(flow.project + (flow.parent == nil ? "" : model.text(" · 子工作流")))
                            .lineLimit(1).foregroundStyle(.secondary)
                        Spacer()
                        Text("\(flow.done) / \(flow.total)" + model.text(" 已验收")).monospacedDigit().foregroundStyle(.secondary)
                    }.font(.caption)
                    HStack {
                        Text(flow.name).font(.system(size: 14, weight: .semibold)).lineLimit(2)
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.tertiary)
                    }
                    GeometryReader { proxy in
                        Capsule().fill(.primary.opacity(0.08))
                            .overlay(alignment: .leading) {
                                Capsule().fill(.indigo)
                                    .frame(width: proxy.size.width * CGFloat(flow.done) / CGFloat(flow.total))
                            }
                    }.frame(height: 5)
                }.contentShape(Rectangle()).padding(.bottom, 9)
            }
            let approvals = tasks.filter(\.needsApproval)
            if !approvals.isEmpty {
                Divider()
                Button {
                    model.open(Destination(group: flow.group, workflow: flow.id, approvals: true))
                } label: {
                    HStack {
                        Label(model.text("处理权限申请"), systemImage: "checklist")
                        Spacer()
                        Text(String(approvals.count)).monospacedDigit()
                        Image(systemName: "chevron.right").font(.caption2)
                    }.padding(.vertical, 9).contentShape(Rectangle())
                }.foregroundStyle(Color.accentColor)
            }
            ForEach(tasks) { task in
                Divider()
                Button { model.open(flow.destination(for: task), notice: task.event) } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 7) {
                            Circle().fill(task.color).frame(width: 7, height: 7)
                            Text(task.name).lineLimit(2).multilineTextAlignment(.leading)
                            Spacer(minLength: 2)
                            Text(model.text(task.title)).font(.system(size: 12, weight: .medium))
                                .foregroundStyle(task.color).fixedSize()
                            if let percent = task.percent, !task.attention {
                                Text("\(Int(min(100,max(0,percent))))%").font(.caption).monospacedDigit()
                            }
                        }
                        Text([task.platform, task.agent == "本机开发者" ? model.text("本机开发者") : task.agent, task.summary].compactMap { $0 }
                            .filter { !$0.isEmpty }.joined(separator: " · "))
                            .lineLimit(1).font(.caption).foregroundStyle(.secondary).padding(.leading, 14)
                    }.padding(.vertical, 9).contentShape(Rectangle())
                }
            }
        }.buttonStyle(.plain).padding(.horizontal, 12).padding(.top, 11).padding(.bottom, 2).card()
    }

    private func notification(_ item: Notice) -> some View {
        Button { model.open(item.target, notice: item.id) } label: {
            HStack(alignment: .top, spacing: 9) {
                Image(systemName: item.complete ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                    .foregroundStyle(item.complete ? Color.green : .orange)
                VStack(alignment: .leading, spacing: 5) {
                    HStack {
                        Text(model.noticeTitle(item.title)).fontWeight(.medium).lineLimit(2)
                        Spacer()
                        if !item.read { Circle().fill(Color.accentColor).frame(width: 6, height: 6) }
                    }
                    Text(item.body).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    Text(Date(timeIntervalSince1970: item.time), format: .dateTime.month().day().hour().minute())
                        .font(.caption2).foregroundStyle(.secondary)
                }
            }.multilineTextAlignment(.leading).padding(12).contentShape(Rectangle()).card()
        }.buttonStyle(.plain)
    }
}

private extension View {
    func card() -> some View {
        background(RoundedRectangle(cornerRadius: 11).fill(Color(nsColor: NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
                ? NSColor(white: 0.168, alpha: 1) : .white
        })))
            .overlay(RoundedRectangle(cornerRadius: 11).strokeBorder(.primary.opacity(0.09)))
    }
}
