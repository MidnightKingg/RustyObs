import AppKit
import WebKit
import ScreenCaptureKit

setvbuf(stdout, nil, _IOLBF, 0)
let begun = Date()
func say(_ s: String) { print(String(format: "%6.2f  ", Date().timeIntervalSince(begun)) + s) }

final class Hidden: NSWindow {
    override var occlusionState: NSWindow.OcclusionState { .visible }
    override var canBecomeKey: Bool { true }
    override func constrainFrameRect(_ r: NSRect, to s: NSScreen?) -> NSRect { r }
}

final class Out: NSObject, SCStreamOutput, SCStreamDelegate {
    let lock = NSLock()
    var frames: [(Date, [[UInt8]])] = []
    var others = 0
    var size = (0, 0)
    func stream(_ s: SCStream, didOutputSampleBuffer b: CMSampleBuffer, of type: SCStreamOutputType) {
        guard let a = CMSampleBufferGetSampleAttachmentsArray(b, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let raw = a.first?[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete, let p = b.imageBuffer else { lock.lock(); others += 1; lock.unlock(); return }
        CVPixelBufferLockBaseAddress(p, .readOnly)
        let (w, h, row) = (CVPixelBufferGetWidth(p), CVPixelBufferGetHeight(p), CVPixelBufferGetBytesPerRow(p))
        let base = CVPixelBufferGetBaseAddress(p)!.assumingMemoryBound(to: UInt8.self)
        let look = [1, 2, 3].map { n -> [UInt8] in let at = h / 2 * row + w * n / 4 * 4; return (0..<4).map { base[at + $0] } }
        CVPixelBufferUnlockBaseAddress(p, .readOnly)
        lock.lock(); size = (w, h); frames.append((Date(), look)); lock.unlock()
    }
    func stream(_ s: SCStream, didStopWithError e: Error) { say("   STREAM STOPPED: \(e)") }
    func take() -> [(Date, [[UInt8]])] { lock.lock(); defer { lock.unlock() }; let f = frames; frames = []; return f }
}

func wait(_ s: Double) async { try? await Task.sleep(nanoseconds: UInt64(s * 1e9)) }

func content(own: Bool) async -> SCShareableContent? {
    await withCheckedContinuation { (c: CheckedContinuation<SCShareableContent?, Never>) in
        let done: (SCShareableContent?, Error?) -> Void = { all, e in if let e { say("   content: \(e)") }; c.resume(returning: all) }
        if own, #available(macOS 14.4, *) { SCShareableContent.getCurrentProcessShareableContent(completionHandler: done) }
        else { SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false, completionHandler: done) }
    }
}

@MainActor func film(_ window: NSWindow, _ size: (Int, Int), fps: Int32 = 60) async -> (SCStream, Out)? {
    let before = Date()
    guard let all = await content(own: true) else { return nil }
    guard let one = all.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }) else { say("   the window is not in the list of \(all.windows.count)"); return nil }
    let how = SCStreamConfiguration()
    how.pixelFormat = kCVPixelFormatType_32BGRA
    how.colorSpaceName = CGColorSpace.sRGB
    how.minimumFrameInterval = CMTime(value: 1, timescale: fps)
    how.queueDepth = 6
    how.showsCursor = false
    how.ignoreShadowsSingleWindow = true
    how.width = size.0; how.height = size.1
    let out = Out()
    let s = SCStream(filter: SCContentFilter(desktopIndependentWindow: one), configuration: how, delegate: out)
    do { try s.addStreamOutput(out, type: .screen, sampleHandlerQueue: DispatchQueue(label: "x")); try await s.startCapture() } catch { say("   stream: \(error)"); return nil }
    say(String(format: "   stream started in %.0f ms", Date().timeIntervalSince(before) * 1000))
    return (s, out)
}

@MainActor func js(_ web: WKWebView, _ text: String) async -> String {
    do { return "\(try await web.callAsyncJavaScript(text, arguments: [:], in: nil, contentWorld: .page) ?? "nil")" } catch { return "error \(error)" }
}

final class Guide: NSObject, WKNavigationDelegate, WKUIDelegate {
    var committed: Date?
    func webView(_ w: WKWebView, didCommit n: WKNavigation!) { committed = Date() }
    func webView(_ w: WKWebView, didFailProvisionalNavigation n: WKNavigation!, withError e: Error) { say("   failed: \(e)") }
    func webViewWebContentProcessDidTerminate(_ w: WKWebView) { say("   web process ended") }
    func webView(_ w: WKWebView, decidePolicyFor a: WKNavigationAction) async -> WKNavigationActionPolicy { say("   policy \(a.request.url?.absoluteString.prefix(60) ?? "") type \(a.navigationType.rawValue) target \(a.targetFrame == nil ? "none" : "there") download \(a.shouldPerformDownload)"); return a.shouldPerformDownload || a.request.url?.scheme == "ms-settings" ? .cancel : .allow }
    func webView(_ w: WKWebView, requestMediaCapturePermissionFor o: WKSecurityOrigin, initiatedByFrame f: WKFrameInfo, type: WKMediaCaptureType) async -> WKPermissionDecision { say("   asked for media"); return .deny }
}
let guide = Guide()

let page = """
<!doctype html><meta charset=utf-8><style>div{position:fixed;top:0;height:100%;width:25%}</style><div style='left:12%;background:rgba(0,255,0,.5)'></div>
<div id=n style='left:62%'></div><script>window.n=0;(function f(){n=n+1;document.getElementById('n').style.background=`rgb(${n*8%256},0,255)`;requestAnimationFrame(f)})()</script>
"""

@MainActor func open(_ size: (Double, Double), at: NSPoint, level: Int?, _ html: String, zoom: Double = 1, store: WKWebsiteDataStore = .nonPersistent()) -> (Hidden, WKWebView) {
    let window = Hidden(contentRect: NSRect(x: at.x, y: at.y, width: size.0, height: size.1), styleMask: .borderless, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.isOpaque = false; window.backgroundColor = .clear; window.hasShadow = false; window.ignoresMouseEvents = true
    window.colorSpace = .sRGB
    window.collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle]
    window.animationBehavior = .none
    if let level { window.level = NSWindow.Level(level) }
    let how = WKWebViewConfiguration()
    how.websiteDataStore = store
    how.mediaTypesRequiringUserActionForPlayback = []
    let web = WKWebView(frame: NSRect(x: 0, y: 0, width: size.0, height: size.1), configuration: how)
    let clear = NSSelectorFromString("_setDrawsBackground:")
    if web.responds(to: clear) { web.setValue(false, forKey: "drawsBackground") } else { say("   NO _setDrawsBackground:") }
    web.navigationDelegate = guide; web.uiDelegate = guide
    web.pageZoom = zoom
    window.contentView!.addSubview(web)
    window.orderFrontRegardless()
    guide.committed = nil
    web.loadHTMLString(html, baseURL: URL(string: "https://example.invalid/"))
    return (window, web)
}

func brief(_ f: [(Date, [[UInt8]])], since: Date) -> String {
    var last: [[UInt8]] = []; var text = ""
    for (at, look) in f where [look[0], [look[2][3]]] != last { last = [look[0], [look[2][3]]]; text += String(format: " %+.0f:", at.timeIntervalSince(since) * 1000) + "\(look[0])/\(look[1])/\(look[2])" }
    return text
}

func rows(_ b: CMSampleBuffer?) -> String { "" }
final class Raw: NSObject, SCStreamOutput, SCStreamDelegate {
    let lock = NSLock(); var last: CVPixelBuffer?; var count = 0; var loud: Float = 0; var sounds = 0; var idle = 0
    func whole() -> (Int, String) { lock.lock(); defer { lock.unlock() }; return (count, "\(idle) without one so far") }
    func stream(_ s: SCStream, didOutputSampleBuffer b: CMSampleBuffer, of type: SCStreamOutputType) {
        lock.lock(); defer { lock.unlock() }
        if type == .audio {
            sounds += 1
            try? b.withAudioBufferList { list, _ in for x in list { if let d = x.mData { let n = Int(x.mDataByteSize) / 4; let f = d.assumingMemoryBound(to: Float.self); for i in 0..<n { loud = max(loud, abs(f[i])) } } } }
        } else if let p = b.imageBuffer { last = p; count += 1
        } else { idle += 1 }
    }
    func stream(_ s: SCStream, didStopWithError e: Error) { say("   STREAM STOPPED: \(e)") }
    func at(_ points: [(Int, Int)]) -> String {
        lock.lock(); defer { lock.unlock() }
        guard let p = last else { return "no picture" }
        CVPixelBufferLockBaseAddress(p, .readOnly); defer { CVPixelBufferUnlockBaseAddress(p, .readOnly) }
        let row = CVPixelBufferGetBytesPerRow(p); let base = CVPixelBufferGetBaseAddress(p)!.assumingMemoryBound(to: UInt8.self)
        return "\(CVPixelBufferGetWidth(p))x\(CVPixelBufferGetHeight(p)) " + points.map { (x, y) in (0..<4).map { "\(base[y * row + x * 4 + $0])" }.joined(separator: ",") }.joined(separator: " | ")
    }
}

@MainActor func raw(_ window: NSWindow, _ w: Int, _ h: Int) async -> (SCStream, Raw)? {
    guard let all = await content(own: true), let one = all.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }) else { say("   not in the list"); return nil }
    let how = SCStreamConfiguration()
    how.pixelFormat = kCVPixelFormatType_32BGRA; how.colorSpaceName = CGColorSpace.sRGB; how.minimumFrameInterval = CMTime(value: 1, timescale: 60)
    how.queueDepth = 6; how.showsCursor = false; how.ignoreShadowsSingleWindow = true; how.width = w; how.height = h
    let out = Raw(); let s = SCStream(filter: SCContentFilter(desktopIndependentWindow: one), configuration: how, delegate: out)
    do { try s.addStreamOutput(out, type: .screen, sampleHandlerQueue: DispatchQueue(label: "x")); try await s.startCapture() } catch { say("   stream: \(error)"); return nil }
    return (s, out)
}

var kept: [AnyObject] = []
func retina() -> CGDirectDisplayID? {
    let modes = CGDisplayCopyAllDisplayModes(CGMainDisplayID(), [kCGDisplayShowDuplicateLowResolutionModes as String: true] as CFDictionary) as? [CGDisplayMode] ?? []
    say("   modes: " + modes.map { "\($0.width)x\($0.height)@\($0.pixelWidth)" }.joined(separator: " "))
    guard let D = NSClassFromString("CGVirtualDisplayDescriptor") as? NSObject.Type, let S = NSClassFromString("CGVirtualDisplaySettings") as? NSObject.Type,
          let V = NSClassFromString("CGVirtualDisplay") as? NSObject.Type, let M = NSClassFromString("CGVirtualDisplayMode") as? NSObject.Type else { say("   no virtual displays"); return nil }
    let d = D.init()
    d.setValue("Test", forKey: "name"); d.setValue(2560, forKey: "maxPixelsWide"); d.setValue(1600, forKey: "maxPixelsHigh")
    d.setValue(NSValue(size: NSSize(width: 300, height: 190)), forKey: "sizeInMillimeters"); d.setValue(0x1234, forKey: "productID"); d.setValue(0x3456, forKey: "vendorID"); d.setValue(1, forKey: "serialNum")
    d.setValue(DispatchQueue.main, forKey: "queue")
    typealias Make = @convention(c) (AnyObject, Selector, UInt32, UInt32, Double) -> Unmanaged<AnyObject>
    let alloc = NSSelectorFromString("alloc"), make = NSSelectorFromString("initWithWidth:height:refreshRate:")
    let raw = (M as AnyObject).perform(alloc)!.takeUnretainedValue()
    let mode = unsafeBitCast(class_getMethodImplementation(M, make)!, to: Make.self)(raw, make, 1280, 800, 60).takeUnretainedValue()
    let s = S.init(); s.setValue(1, forKey: "hiDPI"); s.setValue([mode], forKey: "modes")
    let v = (V as AnyObject).perform(alloc)!.takeUnretainedValue().perform(NSSelectorFromString("initWithDescriptor:"), with: d)!.takeUnretainedValue()
    typealias Apply = @convention(c) (AnyObject, Selector, AnyObject) -> Bool
    let apply = NSSelectorFromString("applySettings:")
    say("   applied: \(unsafeBitCast(class_getMethodImplementation(V, apply)!, to: Apply.self)(v, apply, s))")
    kept = [d, s, v, mode]
    return v.value(forKey: "displayID") as? CGDirectDisplayID
}

// One kind of window, its stream, and what it gives.
@MainActor final class Kind {
    let name: String, window: Hidden, web: WKWebView
    var stream: SCStream?, out = Raw(), counts: [String] = []
    init(_ name: String, at: NSPoint = .zero, level: Int, behavior: NSWindow.CollectionBehavior, alpha: Double = 1) {
        self.name = name
        (window, web) = open((320, 180), at: at, level: level, page)
        window.collectionBehavior = behavior; window.alphaValue = alpha
    }
    func begin(_ filter: SCContentFilter? = nil) async {
        guard let all = await content(own: true), let one = all.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }) else { say("   \(name): not in the list"); return }
        let how = SCStreamConfiguration()
        how.pixelFormat = kCVPixelFormatType_32BGRA; how.colorSpaceName = CGColorSpace.sRGB; how.minimumFrameInterval = CMTime(value: 1, timescale: 60)
        how.queueDepth = 6; how.showsCursor = false; how.ignoreShadowsSingleWindow = true; how.width = 320; how.height = 180
        let filter = filter ?? SCContentFilter(desktopIndependentWindow: one)
        if name.contains("display filter") { how.sourceRect = CGRect(x: 0, y: NSScreen.screens[0].frame.height - 180, width: 320, height: 180); if #available(macOS 14.0, *) { how.backgroundColor = .clear } }
        let s = SCStream(filter: filter, configuration: how, delegate: out)
        do { try s.addStreamOutput(out, type: .screen, sampleHandlerQueue: DispatchQueue(label: name)); try await s.startCapture(); stream = s } catch { say("   \(name): \(error)") }
    }
}
@MainActor func measure(_ kinds: [Kind], _ what: String) async {
    let before = kinds.map { $0.out.whole().0 }
    var own: [String] = []
    for k in kinds { own.append(await js(k.web, "return n")) }
    await wait(2)
    say("   -- \(what)")
    for (i, k) in kinds.enumerated() {
        let (count, complete) = k.out.whole()
        say("      \(k.name): \(count - before[i]) pictures (\(complete)), page drew \((Int(await js(k.web, "return n")) ?? 0) - (Int(own[i]) ?? 0)), colour \(k.out.at([(80, 90)])), on this Space \(k.window.isOnActiveSpace)")
    }
}

@MainActor func experiment() async {
    say("macOS \(ProcessInfo.processInfo.operatingSystemVersionString), may look: \(CGPreflightScreenCaptureAccess())")
    let under = Int(CGWindowLevelForKey(.desktopWindow)) - 1
    let all: NSWindow.CollectionBehavior = [.canJoinAllSpaces, .ignoresCycle, .fullScreenAuxiliary]
    let screen = NSScreen.screens[0].frame
    var kinds = [
        Kind("A under the desktop", level: under, behavior: all.union(.stationary)),
        Kind("B same, not stationary", level: under, behavior: all),
        Kind("C same, all programs", level: under, behavior: all.union(NSWindow.CollectionBehavior(rawValue: 1 << 18))),
        Kind("D usual level, last", level: 0, behavior: all),
        Kind("E over all, one point of it", at: NSPoint(x: screen.maxX - 1, y: screen.maxY - 1), level: Int(CGWindowLevelForKey(.statusWindow)), behavior: all.union(.stationary)),
        Kind("F over all, alpha 0", level: Int(CGWindowLevelForKey(.statusWindow)), behavior: all.union(.stationary), alpha: 0),
        Kind("G over all, alpha 0.004", level: Int(CGWindowLevelForKey(.statusWindow)), behavior: all.union(.stationary), alpha: 0.004),
        Kind("H just under usual", level: -1, behavior: all.union(.stationary)),
        Kind("I display filter", level: under, behavior: all.union(.stationary)),
        Kind("J over all, beside the display", at: NSPoint(x: screen.maxX + 50, y: 0), level: Int(CGWindowLevelForKey(.statusWindow)), behavior: all.union(.stationary)),
    ]
    kinds[3].window.orderBack(nil)
    await wait(1)
    for k in kinds {
        if k.name.contains("display filter"), let c = await content(own: true), let one = c.windows.first(where: { $0.windowID == CGWindowID(k.window.windowNumber) }) {
            say("   own content has \(c.displays.count) displays")
            if let d = c.displays.first { await k.begin(SCContentFilter(display: d, including: [one])) }
        } else { await k.begin() }
    }
    await measure(kinds, "on the desktop")
    let other = Process(); other.executableURL = URL(fileURLWithPath: CommandLine.arguments[0]); other.arguments = ["big"]
    try? other.run()
    await wait(5)
    say("   in front: \(NSWorkspace.shared.frontmostApplication?.processIdentifier == other.processIdentifier)")
    await measure(kinds, "while another program fills the display")
    let late = Kind("K as A, opened now", level: under, behavior: all.union(.stationary)); await late.begin(); kinds.append(late)
    let again = Kind("L as A, stream begun again", level: under, behavior: all.union(.stationary)); await again.begin(); await wait(0.5); try? await again.stream?.stopCapture(); await again.begin(); kinds.append(again)
    let polled = kinds[0]
    if let c = await content(own: true), let one = c.windows.first(where: { $0.windowID == CGWindowID(polled.window.windowNumber) }) {
        let how = SCStreamConfiguration(); how.width = 320; how.height = 180; how.pixelFormat = kCVPixelFormatType_32BGRA; how.colorSpaceName = CGColorSpace.sRGB
        let since = Date(); var different = Set<String>(); var n = 0
        while Date().timeIntervalSince(since) < 2 {
            if let b = try? await SCScreenshotManager.captureSampleBuffer(contentFilter: SCContentFilter(desktopIndependentWindow: one), configuration: how), let p = b.imageBuffer {
                let r = Raw(); r.last = p; different.insert(r.at([(80, 90), (240, 90)])); n += 1
            } else { say("   no single picture"); break }
        }
        say("   single pictures of A: \(n) in 2 s, \(different.count) different, such as \(different.first ?? "")")
    }
    // The one that is raised only while something fills the display.
    kinds[7].window.level = NSWindow.Level(Int(CGWindowLevelForKey(.statusWindow))); kinds[7].window.alphaValue = 0
    await measure(kinds, "the same, H is raised with alpha 0 now")
    other.terminate(); other.waitUntilExit()
    await wait(3)
    await measure(kinds, "on the desktop again")
    for k in kinds { try? await k.stream?.stopCapture(); k.window.close() }
    say("== a Retina display")
    if retina() != nil {
        await wait(2)
        if let s = NSScreen.screens.first(where: { $0.backingScaleFactor == 2 }) {
            let stripes = "<!doctype html><style>html{height:100%}body{margin:0;height:100%;background:repeating-linear-gradient(90deg,#000 0 1px,#fff 1px 2px)}</style>"
            for (w, h) in [(640.0, 360.0), (641.0, 361.0), (1920.0, 1080.0)] {
                let (wide, high) = ((w / 2).rounded(.up), (h / 2).rounded(.up))
                let (window, web) = open((wide, high), at: s.frame.origin, level: under, stripes, zoom: 0.5)
                if let (st, out) = await raw(window, Int(wide * 2), Int(high * 2)) {
                    await wait(1.2)
                    say("   stripes \(out.at((100..<104).map { ($0, 100) })) frame \(window.frame) \(await js(web, "return innerWidth + ' ' + innerHeight + ' ' + devicePixelRatio"))")
                    try? await st.stopCapture()
                }
                window.close()
            }
        }
    }
    say("done")
    exit(0)
}

if CommandLine.arguments.last == "big" {
    let app = NSApplication.shared
    app.setActivationPolicy(.regular)
    let big = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 500, height: 400), styleMask: [.titled, .resizable, .closable], backing: .buffered, defer: false)
    big.collectionBehavior = .fullScreenPrimary; big.backgroundColor = .purple
    DispatchQueue.main.async { big.makeKeyAndOrderFront(nil); app.activate(ignoringOtherApps: true) }
    DispatchQueue.main.asyncAfter(deadline: .now() + 1) { big.toggleFullScreen(nil) }
    DispatchQueue.main.asyncAfter(deadline: .now() + 4) { say("   other: fills it \(big.styleMask.contains(.fullScreen)) \(big.frame)") }
    app.run()
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
Task { @MainActor in await experiment() }
app.run()
