// One picture of a page in WKWebView, the engine of the macOS app (VFS-62 R4): headless Chrome
// hides what only WebKit draws differently. Run by webkit.mjs.
// Run: swift webkit.swift <url> <width> <height> <light|dark> <out.png> <script>
// The script is the body of an async function: it takes the page to the state to look at.

import AppKit
import WebKit

func fail(_ message: String) -> Never {
  FileHandle.standardError.write(Data((message + "\n").utf8))
  exit(1)
}

final class Shot: NSObject, WKNavigationDelegate {
  let out: String, script: String
  init(out: String, script: String) { self.out = out; self.script = script }

  func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
    view.callAsyncJavaScript(script, arguments: [:], in: nil, in: .page) { result in
      if case .failure(let error) = result { fail("script: \(error)") }
      view.takeSnapshot(with: nil) { image, error in
        guard let tiff = image?.tiffRepresentation, let bitmap = NSBitmapImageRep(data: tiff),
              let png = bitmap.representation(using: .png, properties: [:]) else { fail("snapshot: \(String(describing: error))") }
        do { try png.write(to: URL(fileURLWithPath: self.out)) } catch { fail("write: \(error)") }
        exit(0)
      }
    }
  }
}

let args = CommandLine.arguments
guard args.count == 7, let url = URL(string: args[1]), let width = Double(args[2]), let height = Double(args[3]) else {
  fail("usage: webkit.swift <url> <width> <height> <light|dark> <out.png> <script>")
}
let app = NSApplication.shared
app.setActivationPolicy(.prohibited) // no Dock icon, never takes the focus
app.appearance = NSAppearance(named: args[4] == "dark" ? .darkAqua : .aqua)
let frame = NSRect(x: 0, y: 0, width: width, height: height)
// Never shown: a window off the screen gives the page its size and theme.
let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
let view = WKWebView(frame: frame)
let shot = Shot(out: args[5], script: args[6])
view.navigationDelegate = shot
window.contentView = view
view.load(URLRequest(url: url))
DispatchQueue.main.asyncAfter(deadline: .now() + 60) { fail("timed out") }
app.run()
