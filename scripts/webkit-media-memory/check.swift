import AppKit
import WebKit

// WebKit media memory regression check.
//
// Mounts 30 looping video stickers plus a regular video and an audio element, releases and
// removes them with the same steps as releaseMedia(), repeats 30 times, then measures the WebKit
// page (WebContent) and GPU process footprints. Exits non-zero when the page process stays above
// 300 MB or the GPU process above 150 MB after all cycles.

let repoScriptDir = URL(fileURLWithPath: CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ".")
let fm = FileManager.default
let tempDir = fm.temporaryDirectory.appendingPathComponent("webkit-media-memory-\(UUID().uuidString)")
let PAGE_LIMIT_MB = 300.0
let GPU_LIMIT_MB = 150.0
let CYCLES = 30
let STICKERS = 30

func sh(_ cmd: String) -> String {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/bin/sh")
    p.arguments = ["-c", cmd]
    let out = Pipe()
    let err = Pipe()
    p.standardInput = FileHandle.nullDevice
    p.standardOutput = out
    p.standardError = err
    try? p.run()
    p.waitUntilExit()
    return String(data: out.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
}

func parseMemoryMB(_ line: String) -> Double? {
    // footprint prints e.g. "Footprint: 137 MB" or "Footprint: 1.2 GB".
    let tokens = line.split(separator: " ").map(String.init)
    for (i, token) in tokens.enumerated() {
        if let value = Double(token), i + 1 < tokens.count {
            let unit = tokens[i + 1].uppercased()
            if unit.hasPrefix("GB") { return value * 1024 }
            if unit.hasPrefix("MB") { return value }
            if unit.hasPrefix("KB") { return value / 1024 }
            if unit.hasPrefix("B") { return value / (1024 * 1024) }
        }
    }
    return nil
}

func footprintMB(_ processName: String) -> (raw: String, mb: Double?) {
    let pid = sh("pgrep -n -f \(processName)").trimmingCharacters(in: .whitespacesAndNewlines)
    if pid.isEmpty { return ("n/a", nil) }
    let line = sh("footprint -p \(pid) 2>/dev/null | grep -m1 -i 'footprint:'")
        .trimmingCharacters(in: .whitespacesAndNewlines)
    let value = line.components(separatedBy: "Footprint:").last?.trimmingCharacters(in: .whitespaces) ?? line
    return (value, parseMemoryMB(line))
}

func cleanupTempDir() {
    try? fm.removeItem(at: tempDir)
}

func fail(_ message: String) -> Never {
    cleanupTempDir()
    FileHandle.standardError.write(("webkit-media-memory: " + message + "\n").data(using: .utf8)!)
    exit(1)
}

if !fm.fileExists(atPath: repoScriptDir.appendingPathComponent("page.html").path) {
    fail("page.html not found in \(repoScriptDir.path)")
}

do {
    try fm.createDirectory(at: tempDir, withIntermediateDirectories: true)
    try fm.copyItem(at: repoScriptDir.appendingPathComponent("page.html"), to: tempDir.appendingPathComponent("page.html"))
} catch {
    fail("cannot prepare temp dir: \(error)")
}

defer { cleanupTempDir() }

let stickerPath = tempDir.appendingPathComponent("sticker.webm").path
let videoPath = tempDir.appendingPathComponent("video.mp4").path
let audioPath = tempDir.appendingPathComponent("audio.wav").path
let ffmpeg = """
ffmpeg -nostdin -y -loglevel error -f lavfi -i "color=c=black@0.0:s=512x512:r=30:d=3,format=yuva420p,geq=lum='128+100*sin((X+Y+T*200)/40)':cb=128:cr=128:a='if(lt(hypot(X-256,Y-256),200+20*sin(T*6)),255,0)'" -c:v libvpx-vp9 -pix_fmt yuva420p -b:v 400k -auto-alt-ref 0 "\(stickerPath)" && \
ffmpeg -nostdin -y -loglevel error -f lavfi -i "testsrc=size=320x240:rate=30:duration=2" -c:v libx264 -pix_fmt yuv420p -movflags +faststart "\(videoPath)" && \
ffmpeg -nostdin -y -loglevel error -f lavfi -i "sine=frequency=440:duration=3" -c:a pcm_s16le "\(audioPath)"
"""
let p = Process()
p.executableURL = URL(fileURLWithPath: "/bin/sh")
p.arguments = ["-c", ffmpeg]
p.standardInput = FileHandle.nullDevice
p.standardOutput = FileHandle.standardError
p.standardError = FileHandle.standardError
try? p.run()
p.waitUntilExit()
if p.terminationStatus != 0
    || !fm.fileExists(atPath: stickerPath)
    || !fm.fileExists(atPath: videoPath)
    || !fm.fileExists(atPath: audioPath) {
    fail("ffmpeg failed to generate sample media (is ffmpeg installed?)")
}

class D: NSObject, NSApplicationDelegate {
    var win: NSWindow!
    var web: WKWebView!

    func applicationDidFinishLaunching(_ n: Notification) {
        win = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 1200, height: 900), styleMask: [.titled], backing: .buffered, defer: false)
        win.title = "Alloy media memory check (closes itself)"
        web = WKWebView(frame: win.contentView!.bounds)
        win.contentView!.addSubview(web)
        win.makeKeyAndOrderFront(nil)
        web.loadFileURL(tempDir.appendingPathComponent("page.html"), allowingReadAccessTo: tempDir)
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) { self.run(0) }
    }

    // Each cycle mounts 30 stickers, a regular video and an audio element, lets them play,
    // then unmounts everything with the release steps.
    func run(_ cycle: Int) {
        if cycle >= CYCLES {
            web.evaluateJavaScript("clearAll()") { _, _ in
                DispatchQueue.main.asyncAfter(deadline: .now() + 10) { self.finish() }
            }
            return
        }
        web.evaluateJavaScript("addMixed()") { _, _ in
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                self.web.evaluateJavaScript("clearAll()") { _, _ in
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1) { self.run(cycle + 1) }
                }
            }
        }
    }

    func finish() {
        web.evaluateJavaScript("playing()") { r, _ in
            let page = footprintMB("com.apple.WebKit.WebContent")
            let gpu = footprintMB("com.apple.WebKit.GPU")
            print(String(format: "removed all (after %d cycles) playing=%@  WebContent=%@  GPU=%@", CYCLES, "\(r ?? "-")", page.raw, gpu.raw))
            fflush(stdout)
            if let mb = page.mb, mb > PAGE_LIMIT_MB {
                fail(String(format: "WebContent %.0f MB exceeds %.0f MB limit", mb, PAGE_LIMIT_MB))
            }
            if let mb = gpu.mb, mb > GPU_LIMIT_MB {
                fail(String(format: "GPU %.0f MB exceeds %.0f MB limit", mb, GPU_LIMIT_MB))
            }
            if page.mb == nil || gpu.mb == nil {
                fail("could not read WebContent/GPU footprint")
            }
            print(String(format: "PASS: WebContent %.0f MB <= %.0f MB, GPU %.0f MB <= %.0f MB", page.mb!, PAGE_LIMIT_MB, gpu.mb!, GPU_LIMIT_MB))
            fflush(stdout)
            cleanupTempDir()
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { NSApp.terminate(nil) }
        }
    }
}

let app = NSApplication.shared
let delegate = D()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
