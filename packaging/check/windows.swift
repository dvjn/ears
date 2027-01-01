// What a process has on screen: `windows <pid>` prints one line per window
// (layer, size, position, title), `windows all` those of every process.
import AppKit

let pid = Int(CommandLine.arguments[1])
for w in CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]] {
    if let pid, w["kCGWindowOwnerPID"] as? Int != pid { continue }
    let b = w["kCGWindowBounds"] as! [String: Double]
    print("layer=\(w["kCGWindowLayer"]!)", "size=\(Int(b["Width"]!))x\(Int(b["Height"]!))",
          "at=\(Int(b["X"]!)),\(Int(b["Y"]!))", "owner=\(w["kCGWindowOwnerName"] ?? "")",
          "title=\(w["kCGWindowName"] ?? "")")
}
