import AppKit
import WebKit
import UniformTypeIdentifiers

// Only the native file picker supplies source paths. Web content refers to a
// previously registered pair of links by its local ID, including after import.
struct CodeLink {
    let folder: URL
    let source: URL

    var current: URL { folder.appendingPathComponent("Current").appendingPathComponent(source.lastPathComponent) }
    var snapshot: URL { folder.appendingPathComponent("Snapshot").appendingPathComponent(source.lastPathComponent) }
    var archive: URL { folder.appendingPathComponent("Archive").appendingPathComponent(source.lastPathComponent) }

    static let extensions = [
        "kt", "kts", "java", "swift", "h", "m", "mm", "ets", "ts", "tsx", "js", "jsx",
        "cpp", "c", "cc", "hpp", "rs", "dart", "py", "go", "json", "json5", "xml",
        "gradle", "toml", "yaml", "yml", "plist", "strings", "proto", "css", "txt", "md"
    ]

    enum Issue: String, LocalizedError {
        case invalid = "本机找不到这份关联，请重新选择代码文件"
        case unsupported = "请选择可读取的源代码或文本文件"
        case missing = "源文件已移动或无法读取，可查看只读快照或重新关联"
        case missingSnapshot = "找不到关联时保存的快照"
        case failed = "软链接已失效，请重新关联文件"
        var errorDescription: String? { rawValue }
    }

    static func create(source input: URL, in root: URL, previous: URL? = nil) throws -> CodeLink {
        let source = input.resolvingSymlinksInPath()
        let files = FileManager.default
        guard extensions.contains(source.pathExtension.lowercased()),
              try source.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true,
              files.isReadableFile(atPath: source.path) else { throw Issue.unsupported }

        let folder = root.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let link = CodeLink(folder: folder, source: source)
        try files.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        do {
            for directory in ["Current", "Snapshot", "Archive"] {
                try files.createDirectory(at: folder.appendingPathComponent(directory), withIntermediateDirectories: false)
            }
            try files.copyItem(at: source, to: link.archive)
            try files.setAttributes([.posixPermissions: 0o444], ofItemAtPath: link.archive.path)
            try files.createSymbolicLink(at: link.current, withDestinationURL: source)
            try files.createSymbolicLink(at: link.snapshot, withDestinationURL: link.archive)
            try source.path.write(to: folder.appendingPathComponent("source.txt"), atomically: true, encoding: .utf8)
            try link.saveChanges(previous: previous)
            return link
        } catch {
            try? files.removeItem(at: folder)
            throw error
        }
    }

    static func load(id: String, in root: URL) throws -> CodeLink {
        guard let uuid = UUID(uuidString: id) else { throw Issue.invalid }
        let folder = root.appendingPathComponent(uuid.uuidString, isDirectory: true)
        guard let path = try? String(contentsOf: folder.appendingPathComponent("source.txt"), encoding: .utf8),
              path.hasPrefix("/") else { throw Issue.invalid }
        let source = URL(fileURLWithPath: path)
        guard extensions.contains(source.pathExtension.lowercased()) else { throw Issue.invalid }
        return CodeLink(folder: folder, source: source)
    }

    func resolve(snapshot useSnapshot: Bool) throws -> URL {
        let link = useSnapshot ? snapshot : current
        let expected = useSnapshot ? archive : source
        let files = FileManager.default
        guard let path = try? files.destinationOfSymbolicLink(atPath: link.path),
              path.hasPrefix("/") else { throw Issue.failed }
        guard files.isReadableFile(atPath: expected.path),
              let properties = try? expected.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              properties.isRegularFile == true, properties.isSymbolicLink != true else {
            throw useSnapshot ? Issue.missingSnapshot : Issue.missing
        }
        let target = expected.resolvingSymlinksInPath()
        guard URL(fileURLWithPath: path).resolvingSymlinksInPath().path == target.path else { throw Issue.failed }
        return target
    }

    // Compare the immutable copy so a save in the editor cannot shift the recorded lines.
    private func run(_ tool: String, _ arguments: [String]) -> (status: Int32, data: Data)? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: tool)
        process.currentDirectoryURL = source.deletingLastPathComponent()
        process.arguments = arguments
        process.environment = ["LC_ALL": "C", "PATH": "/usr/bin:/bin", "GIT_OPTIONAL_LOCKS": "0"]
        let output = Pipe()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, data)
    }

    private func saveChanges(previous: URL?) throws {
        let baseline = folder.appendingPathComponent("baseline")
        defer { try? FileManager.default.removeItem(at: baseline) }
        let before: URL
        let label: String
        if let previous {
            before = previous
            label = "上次快照"
        } else {
            let git = ["--literal-pathspecs", "-c", "core.fsmonitor=false"]
            let name = source.lastPathComponent
            if let head = run("/usr/bin/git", git + ["cat-file", "blob", "HEAD:./" + name]), head.status == 0 {
                try head.data.write(to: baseline)
                before = baseline
                label = "关联时的 HEAD"
            } else if let tracked = run("/usr/bin/git", git + ["ls-files", "--stage", "-z", "--", name]),
                      tracked.status == 0, !tracked.data.isEmpty {
                try Data().write(to: baseline)
                before = baseline
                label = "Git 新增文件"
            } else {
                return
            }
        }
        guard let diff = run("/usr/bin/diff", ["-U", "0", before.path, archive.path]),
              diff.status == 0 || diff.status == 1,
              diff.status == 0 || diff.data.starts(with: Data("--- ".utf8)) else { return }
        try diff.data.write(to: folder.appendingPathComponent("changes.diff"))
        try label.write(to: folder.appendingPathComponent("base.txt"), atomically: true, encoding: .utf8)
    }

    var reference: [String: String] {
        ["id": folder.lastPathComponent, "name": source.lastPathComponent,
         "current": current.path, "snapshot": snapshot.path]
    }

    @MainActor func details() -> [String: String] {
        var result = reference
        result["source"] = source.path
        result["archive"] = archive.path
        let original = try? resolve(snapshot: false)
        let copy = try? resolve(snapshot: true)
        if let file = original ?? copy, let app = NSWorkspace.shared.urlForApplication(toOpen: file) {
            result["app"] = app.deletingPathExtension().lastPathComponent
        }
        if original == nil { result["missing"] = "current" }
        if let copy, let file = try? FileHandle(forReadingFrom: copy) {
            defer { try? file.close() }
            // A successful read at EOF returns nil for an empty file.
            if let data = try? (file.read(upToCount: 2_000_001) ?? Data()),
               data.count <= 2_000_000, !data.contains(0) {
                result["content"] = String(decoding: data, as: UTF8.self)
            }
            if let label = try? String(contentsOf: folder.appendingPathComponent("base.txt"), encoding: .utf8),
               let diff = try? String(contentsOf: folder.appendingPathComponent("changes.diff"), encoding: .utf8) {
                result["base"] = label
                result["patch"] = diff
            }
        } else {
            result["missingSnapshot"] = "snapshot"
        }
        return result
    }
}

@MainActor
final class Preview: NSObject, NSApplicationDelegate, WKUIDelegate, WKScriptMessageHandler, WKScriptMessageHandlerWithReply {
    private var window: NSWindow!
    private var web: WKWebView!

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard let index = Bundle.main.url(forResource: "DevFlow", withExtension: "html") else {
            NSApp.terminate(nil)
            return
        }
        let menu = NSMenu()
        let application = menu.addItem(withTitle: "DevFlow", action: nil, keyEquivalent: "")
        application.submenu = NSMenu()
        application.submenu?.addItem(withTitle: "退出 DevFlow", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let file = menu.addItem(withTitle: "文件", action: nil, keyEquivalent: "")
        file.submenu = NSMenu(title: "文件")
        file.submenu?.addItem(withTitle: "新建工作流", action: #selector(newWorkflow), keyEquivalent: "n").target = self
        file.submenu?.addItem(withTitle: "保存快照", action: #selector(snapshot), keyEquivalent: "s").target = self
        file.submenu?.addItem(withTitle: "关闭", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        let edit = menu.addItem(withTitle: "编辑", action: nil, keyEquivalent: "")
        edit.submenu = NSMenu(title: "编辑")
        for (label, action, key) in [("撤销","undo:","z"), ("重做","redo:","Z"), ("剪切","cut:","x"), ("复制","copy:","c"), ("粘贴","paste:","v"), ("全选","selectAll:","a")] {
            edit.submenu?.addItem(withTitle: label, action: Selector(action), keyEquivalent: key)
        }
        NSApp.mainMenu = menu
        let bounds = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let rect = NSRect(x: 0, y: 0, width: min(1500, bounds.width - 48), height: min(960, bounds.height - 65))
        window = NSWindow(contentRect: rect, styleMask: [.titled,.closable,.resizable,.miniaturizable], backing: .buffered, defer: false)
        window.title = "DevFlow · 交互原型"
        window.minSize = NSSize(width: 990, height: 650)
        window.center()
        window.setFrameAutosaveName("DevFlowPreview")
        let config = WKWebViewConfiguration()
        config.userContentController.add(self, name: "exportFile")
        config.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "codeLinks")
        web = WKWebView(frame: rect, configuration: config)
        web.uiDelegate = self
        window.contentView = web
        web.loadFileURL(index, allowingReadAccessTo: index.deletingLastPathComponent())
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    @objc private func newWorkflow() {
        web.evaluateJavaScript("if (!modal.open) setup(true)")
    }

    @objc private func snapshot() {
        web.evaluateJavaScript("if (!modal.open) snapshots()")
    }

    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor ([URL]?) -> Void) {
        let picker = NSOpenPanel()
        picker.allowedContentTypes = [.json, .png, .jpeg, .webP]
        picker.allowsMultipleSelection = false
        picker.beginSheetModal(for: window) { response in
            completionHandler(response == .OK ? picker.urls : nil)
        }
    }

    private var codeRoot: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("DevFlow/CodeLinks", isDirectory: true)
    }

    private func chooseCode() async throws -> [String: String]? {
        let panel = NSOpenPanel()
        panel.title = "关联关键代码"
        panel.message = "选择工作区源文件。DevFlow 将创建软链接，并保存关联时的只读快照。"
        panel.prompt = "关联文件"
        panel.allowedContentTypes = CodeLink.extensions.compactMap { UTType(filenameExtension: $0) }
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        guard await panel.beginSheetModal(for: window) == .OK, let url = panel.url else { return nil }
        let root = codeRoot
        return try await Task.detached {
            try CodeLink.create(source: url, in: root).reference
        }.value
    }

    private func openCode(_ url: URL) async throws {
        let workspace = NSWorkspace.shared
        do {
            _ = try await workspace.open(url, configuration: NSWorkspace.OpenConfiguration())
        } catch {
            workspace.activateFileViewerSelecting([url])
            throw NSError(domain: "DevFlow", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "系统未能打开文件，已在 Finder 中选中它，可右键选择「打开方式」"
            ])
        }
    }

    func userContentController(_ userContentController: WKUserContentController,
                               didReceive message: WKScriptMessage,
                               replyHandler: @escaping @MainActor (Any?, String?) -> Void) {
        guard message.name == "codeLinks", message.frameInfo.isMainFrame,
              let index = Bundle.main.url(forResource: "DevFlow", withExtension: "html"),
              message.frameInfo.request.url?.standardizedFileURL.path == index.standardizedFileURL.path,
              let body = message.body as? [String: String], let action = body["action"] else {
            replyHandler(nil, "代码操作仅在 DevFlow 主窗口可用")
            return
        }
        Task { @MainActor in
            do {
                if action == "bind" {
                    replyHandler(try await chooseCode(), nil)
                    return
                }
                let root = codeRoot
                let link = try CodeLink.load(id: body["id"] ?? "", in: root)
                if action == "refresh" {
                    let source = try link.resolve(snapshot: false)
                    let previous = try link.resolve(snapshot: true)
                    let next = try await Task.detached { () -> [String: String]? in
                        if FileManager.default.contentsEqual(atPath: source.path, andPath: previous.path) { return nil }
                        return try CodeLink.create(source: source, in: root, previous: previous).reference
                    }.value
                    replyHandler(next, nil)
                    return
                }
                if action == "details" {
                    replyHandler(link.details(), nil)
                    return
                }
                let file = try link.resolve(snapshot: body["kind"] == "snapshot")
                switch action {
                case "open": try await openCode(file)
                case "reveal": NSWorkspace.shared.activateFileViewerSelecting([file])
                default: throw CodeLink.Issue.invalid
                }
                replyHandler(true, nil)
            } catch {
                replyHandler(nil, error.localizedDescription)
            }
        }
    }

    func userContentController(_ userContentController: WKUserContentController,
                               didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, message.frameInfo.request.url?.isFileURL == true,
              let body = message.body as? [String: String],
              let contents = body["contents"], let name = body["name"] else { return }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = name.replacingOccurrences(of: "/", with: "-")
        panel.beginSheetModal(for: window) { response in
            guard response == .OK, let url = panel.url else { return }
            do {
                try contents.write(to: url, atomically: true, encoding: .utf8)
            } catch {
                NSApp.presentError(error)
            }
        }
    }
}

let application = NSApplication.shared
let delegate = Preview()
application.setActivationPolicy(.regular)
application.delegate = delegate
application.run()
