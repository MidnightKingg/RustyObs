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
    let lock = NSLock(); var last: CVPixelBuffer?; var count = 0; var loud: Float = 0; var sounds = 0
    func stream(_ s: SCStream, didOutputSampleBuffer b: CMSampleBuffer, of type: SCStreamOutputType) {
        lock.lock(); defer { lock.unlock() }
        if type == .audio {
            sounds += 1
            try? b.withAudioBufferList { list, _ in for x in list { if let d = x.mData { let n = Int(x.mDataByteSize) / 4; let f = d.assumingMemoryBound(to: Float.self); for i in 0..<n { loud = max(loud, abs(f[i])) } } } }
        } else if let p = b.imageBuffer { last = p; count += 1 }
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

@MainActor func experiment() async {
    say("macOS \(ProcessInfo.processInfo.operatingSystemVersionString), may look: \(CGPreflightScreenCaptureAccess())")
    let under = Int(CGWindowLevelForKey(.desktopWindow)) - 1
    let corners = "<!doctype html><style>div{position:fixed;width:40px;height:40px}</style><div style='left:0;top:0;background:rgb(255,0,0)'></div><div style='right:0;top:0;background:rgb(0,255,0)'></div><div style='left:0;bottom:0;background:rgb(0,0,255)'></div><div style='right:0;bottom:0;background:rgb(255,255,0)'></div>"
    say("== larger than the display")
    do {
        let (window, web) = open((1920, 1080), at: .zero, level: under, corners)
        if let (s, out) = await raw(window, 1920, 1080) { await wait(1.5); say("   \(out.at([(10, 10), (1910, 10), (10, 1070), (1910, 1070), (960, 540)])) frame \(window.frame) \(await js(web, "return innerWidth + ' ' + innerHeight"))"); try? await s.stopCapture() }
        window.close()
    }
    say("== while something fills the display")
    do {
        let (window, web) = open((640, 360), at: .zero, level: under, page)
        guard let (s, out) = await film(window, (640, 360)) else { return }
        for more in [false, true] {
            if more { window.collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle, .fullScreenAuxiliary] }
            let big = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 500, height: 400), styleMask: [.titled, .resizable, .closable], backing: .buffered, defer: false)
            big.isReleasedWhenClosed = false; big.collectionBehavior = .fullScreenPrimary; big.backgroundColor = .purple
            big.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            await wait(0.5); big.toggleFullScreen(nil); await wait(3)
            _ = out.take(); let n = await js(web, "return n"); await wait(2)
            say("   full screen \(big.styleMask.contains(.fullScreen)) \(big.frame), page on it \(window.isOnActiveSpace): \(out.take().count) pictures in 2 s, own \(n) -> \(await js(web, "return n + document.visibilityState"))")
            if big.styleMask.contains(.fullScreen) { big.toggleFullScreen(nil); await wait(2) }
            big.close()
        }
        try? await s.stopCapture(); window.close()
    }
    say("== sound of a page")
    if CGPreflightScreenCaptureAccess(), let all = await content(own: false), let display = all.displays.first {
        let (window, web) = open((64, 64), at: .zero, level: under, "<!doctype html><script>const c=new AudioContext(),o=c.createOscillator();o.connect(c.destination);o.start()</script>")
        for own in [false, true] {
            let how = SCStreamConfiguration(); how.capturesAudio = true; how.excludesCurrentProcessAudio = own; how.width = 16; how.height = 16
            let out = Raw(); let s = SCStream(filter: SCContentFilter(display: display, excludingApplications: [], exceptingWindows: []), configuration: how, delegate: out)
            do { try s.addStreamOutput(out, type: .audio, sampleHandlerQueue: DispatchQueue(label: "y")); try await s.startCapture() } catch { say("   \(error)") }
            await wait(1.5)
            say("   without our own: \(own), loudest \(out.loud) in \(out.sounds), page: \(await js(web, "return c.state"))")
            _ = web.perform(NSSelectorFromString("_setPageMuted:"), with: nil)
            try? await s.stopCapture()
        }
        window.close()
    }
    say("== a file, and quotes")
    do {
        UserDefaults.standard.register(defaults: ["WebAutomaticQuoteSubstitutionEnabled": false, "WebAutomaticDashSubstitutionEnabled": false, "WebAutomaticTextReplacementEnabled": false])
        let (window, web) = open((64, 64), at: .zero, level: under, "<!doctype html><input id=i autofocus>")
        await wait(1)
        say("   \(await js(web, "i.focus(); document.execCommand('insertText', false, 'hi \"you\" -- (c)'); return i.value"))")
        say("   \(await js(web, "return typeof Notification === 'undefined' ? 'none' : await Promise.race([Notification.requestPermission(), new Promise(r => setTimeout(() => r('no answer'), 2000))])"))")
        window.close()
    }
    say("== cookies")
    do {
        let store = WKWebsiteDataStore.nonPersistent()
        await store.httpCookieStore.setCookie(HTTPCookie(properties: [.name: "mark", .value: "1", .domain: "mark.invalid", .path: "/"])!)
        let (window, web) = open((64, 64), at: .zero, level: under, "<!doctype html>", store: store)
        await wait(1)
        _ = await js(web, "document.cookie='one=1; max-age=9999'")
        for n in 0..<8 {
            if n == 3 { let kill = Process(); kill.executableURL = URL(fileURLWithPath: "/usr/bin/pkill"); kill.arguments = ["-KILL", "-f", "com.apple.WebKit.Networking"]; try? kill.run(); kill.waitUntilExit() }
            let before = Date(); let now = await store.httpCookieStore.allCookies()
            say(String(format: "   %d: %@ in %.0f ms", n, now.map { $0.name + ($0.isSessionOnly ? "" : "+") }.joined(separator: " "), Date().timeIntervalSince(before) * 1000)); await wait(0.3)
        }
        window.close()
    }
    say("== a Retina display")
    if let id = retina() {
        await wait(2)
        for s in NSScreen.screens { say("   screen \(s.frame) scale \(s.backingScaleFactor)") }
        if let s = NSScreen.screens.first(where: { $0.backingScaleFactor == 2 }) {
            let stripes = "<!doctype html><style>body{margin:0;background:repeating-linear-gradient(90deg,#000 0 1px,#fff 1px 2px)}</style>"
            for (w, h) in [(640.0, 360.0), (641.0, 361.0), (1920.0, 1080.0)] {
                for (what, html) in [("stripes", stripes), ("corners", corners)] {
                    let (window, web) = open((w / 2, h / 2), at: s.frame.origin, level: under, html, zoom: 0.5)
                    if let (st, out) = await raw(window, Int(w), Int(h)) {
                        await wait(1.2)
                        let (a, b) = (Int(w) - 10, Int(h) - 10)
                        say("   \(what) \(out.at(what == "stripes" ? (100..<106).map { ($0, 100) } : [(10, 10), (a, 10), (10, b), (a, b)])) frame \(window.frame) \(await js(web, "return innerWidth + ' ' + innerHeight + ' ' + devicePixelRatio"))")
                        try? await st.stopCapture()
                    }
                    window.close()
                }
            }
        }
        _ = id
    }
    say("done")
    exit(0)
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
Task { @MainActor in await experiment() }
app.run()
