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

@MainActor func experiment() async {
    say("macOS \(ProcessInfo.processInfo.operatingSystemVersionString), may look: \(CGPreflightScreenCaptureAccess()), scale \(NSScreen.main?.backingScaleFactor ?? 0), \(NSScreen.main?.frame ?? .zero), \(NSScreen.main?.colorSpace?.localizedName ?? "")")
    let under = Int(CGWindowLevelForKey(.desktopWindow)) - 1
    for (name, at, level) in [("far away", NSPoint(x: -20000, y: -20000), nil as Int?), ("under the desktop", NSPoint(x: 0, y: 0), under), ("in front", NSPoint(x: 0, y: 0), nil), ] {
        say("== \(name)")
        let (window, web) = open((640, 360), at: at, level: level, page)
        guard let (stream, out) = await film(window, (640, 360)) else { window.close(); continue }
        await wait(1)
        _ = out.take()
        let n = await js(web, "return n")
        await wait(3)
        let f = out.take()
        say("   \(f.count) pictures in 3 s, size \(out.size), others \(out.others); page's own \(n) -> \(await js(web, "return n + ' ' + document.visibilityState + ' ' + devicePixelRatio + ' ' + innerWidth"))")
        say("   pixels \(f.last.map { "\($0.1)" } ?? "none"), at \(window.frame), screen \(window.screen == nil ? "none" : "there")")
        for way in ["hidden", "out"] {
            for _ in 0..<3 {
                let off = Date()
                if way == "hidden" { web.isHidden = true } else { window.orderOut(nil) }
                await wait(0.4)
                let gone = out.take()
                let was = await js(web, "return n + document.visibilityState")
                await wait(0.4)
                let still = await js(web, "return n")
                let on = Date()
                if way == "hidden" { web.isHidden = false } else { window.orderFrontRegardless() }
                let shown = Date().timeIntervalSince(on) * 1000
                let answer = await js(web, "return await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => r(document.visibilityState))))")
                let ready = Date().timeIntervalSince(on) * 1000
                await wait(0.4)
                let back = out.take()
                say(String(format: "   %@: %d pictures while off, own %@ -> %@; on took %.0f, two frames %.0f (%@), %d pictures", way, gone.count, was, still, shown, ready, answer, back.count))
                say("      off" + brief(gone, since: off)); say("      on " + brief(back, since: on))
            }
        }
        try? await stream.stopCapture()
        window.close()
    }
    say("== half as large, and zoomed")
    do {
        let (window, web) = open((320, 180), at: NSPoint(x: -20000, y: -20000), level: nil, page, zoom: 0.5)
        if let (s, out) = await film(window, (640, 360), fps: 30) { await wait(2); let f = out.take(); say("   \(f.count) in 2 s at 30, \(f.last.map { "\($0.1)" } ?? "none") \(await js(web, "return innerWidth + ' ' + innerHeight + ' ' + devicePixelRatio + ' ' + matchMedia('(width: 640px)').matches"))"); try? await s.stopCapture() }
        window.close()
    }
    say("== no white before the page")
    for _ in 0..<4 {
        let (window, web) = open((64, 64), at: NSPoint(x: -20000, y: -20000), level: nil, "<!doctype html><div style='position:fixed;top:0;left:0;width:40%;height:100%;background:rgb(0,255,0)'>")
        let on = Date()
        if let (s, out) = await film(window, (64, 64)) { await wait(1); say("   committed \(guide.committed.map { Int($0.timeIntervalSince(on) * 1000) } ?? -1)" + brief(out.take(), since: on)); try? await s.stopCapture() }
        _ = web; window.close()
    }
    say("== questions of a page")
    do {
        let (window, web) = open((64, 64), at: NSPoint(x: -20000, y: -20000), level: nil, "<!doctype html><body>")
        await wait(1)
        for ask in ["typeof Notification", "typeof navigator.mediaDevices", "navigator.geolocation ? await new Promise(r=>navigator.geolocation.getCurrentPosition(()=>r('got'),e=>r('code '+e.code),{timeout:4000})) : 'none'", "navigator.mediaDevices ? await navigator.mediaDevices.getUserMedia({audio:true}).then(()=>'got',e=>e.name) : 'none'", "confirm('?')", "prompt('?')", "window.open('about:blank')", "navigator.userAgent", "'adoptedStyleSheets' in document"] { say("   \(ask.prefix(40)): \(await js(web, "return " + ask))") }
        _ = await js(web, "const a=document.createElement('a');a.href=URL.createObjectURL(new Blob(['x']));a.download='x.txt';document.body.append(a);a.click()")
        _ = await js(web, "setTimeout(()=>location.href='ms-settings:about',100)")
        await wait(1)
        for name in ["_setPageMuted:", "_webProcessIdentifier", "_killWebContentProcess", "_setWindowOcclusionDetectionEnabled:", "_setOverrideDeviceScaleFactor:", "_doAfterNextPresentationUpdate:", "_setDrawsBackground:"] { say("   \(name) \(web.responds(to: NSSelectorFromString(name)))") }
        window.close()
    }
    say("== the user's hand")
    do {
        let (window, web) = open((64, 64), at: NSPoint(x: -20000, y: -20000), level: nil, "<!doctype html><body style='margin:0;height:3000px'><input id=i style='position:fixed;left:0;top:0;width:20px;height:20px'><script>window.log=[];for(const t of ['mousemove','mousedown','click','keydown','keyup','input','wheel','focus','change'])addEventListener(t,e=>log.push(t+(e.key||'')+(e.clientX!==undefined?e.clientX+','+e.clientY:'')+(e.deltaY||'')),true)</script>")
        await wait(1)
        let p = NSPoint(x: 10, y: 54)
        func mouse(_ t: NSEvent.EventType, _ n: Int) -> NSEvent { NSEvent.mouseEvent(with: t, location: p, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: n, pressure: 1)! }
        func key(_ t: NSEvent.EventType, _ c: String, _ code: UInt16) -> NSEvent { NSEvent.keyEvent(with: t, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil, characters: c, charactersIgnoringModifiers: c, isARepeat: false, keyCode: code)! }
        web.mouseMoved(with: mouse(.mouseMoved, 0)); web.mouseDown(with: mouse(.leftMouseDown, 1)); web.mouseUp(with: mouse(.leftMouseUp, 1))
        say("   first responder: \(String(describing: window.firstResponder).prefix(40)), made: \(window.makeFirstResponder(web)), key window: \(window.isKeyWindow)")
        await wait(0.3)
        say("   \(await js(web, "return log.join(' ') + ' | active ' + document.activeElement.tagName + ' ' + document.hasFocus()"))")
        say("   insertText: \(await js(web, "return document.execCommand('insertText', false, 'hi \"you\"') + ' ' + i.value"))")
        let insert = NSSelectorFromString("insertText:")
        if web.responds(to: insert) { web.perform(insert, with: "é") }
        await wait(0.3)
        web.keyDown(with: key(.keyDown, "\r", 36)); web.keyUp(with: key(.keyUp, "\r", 36))
        web.keyDown(with: key(.keyDown, "\u{7f}", 51)); web.keyUp(with: key(.keyUp, "\u{7f}", 51))
        if let c = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: -30, wheel2: 0, wheel3: 0) {
            c.location = CGPoint(x: 30, y: NSScreen.screens[0].frame.height - 30)
            if let e = NSEvent(cgEvent: c) { say("   wheel at \(e.locationInWindow) \(e.scrollingDeltaY) window \(e.windowNumber)"); web.scrollWheel(with: e) }
        }
        await wait(0.5)
        say("   \(await js(web, "return log.join(' ') + ' | value ' + i.value + ' scrolled ' + scrollY"))")
        window.close()
    }
    say("== cookies")
    do {
        let store = WKWebsiteDataStore.nonPersistent()
        final class Eye: NSObject, WKHTTPCookieStoreObserver { func cookiesDidChange(in s: WKHTTPCookieStore) { s.getAllCookies { say("   changed: \($0.map { "\($0.name)=\($0.value) \($0.isSessionOnly)" })") } } }
        let eye = Eye(); store.httpCookieStore.add(eye)
        await store.httpCookieStore.setCookie(HTTPCookie(properties: [.name: "mark", .value: "1", .domain: "mark.invalid", .path: "/"])!)
        let (window, web) = open((64, 64), at: NSPoint(x: -20000, y: -20000), level: nil, "<!doctype html>", store: store)
        await wait(1)
        _ = await js(web, "document.cookie='one=1; max-age=9999'")
        await wait(1)
        let kill = Process(); kill.executableURL = URL(fileURLWithPath: "/usr/bin/pkill"); kill.arguments = ["-KILL", "-f", "com.apple.WebKit.Networking"]; try? kill.run(); kill.waitUntilExit()
        say("   killed: \(kill.terminationStatus)")
        await wait(1)
        _ = await js(web, "document.cookie='two=2; max-age=9999'")
        await wait(1.5)
        let now = await store.httpCookieStore.allCookies()
        say("   now: \(now.map { $0.name })")
        withExtendedLifetime(eye) {}
        window.close()
    }
    say("done")
    exit(0)
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
Task { @MainActor in await experiment() }
app.run()
