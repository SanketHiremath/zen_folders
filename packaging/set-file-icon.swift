// Gives a file (the .dmg) a custom Finder icon: swift set-file-icon.swift <icon.icns> <file>
import AppKit
let a = CommandLine.arguments
guard a.count == 3, let img = NSImage(contentsOfFile: a[1]) else { exit(1) }
exit(NSWorkspace.shared.setIcon(img, forFile: a[2], options: []) ? 0 : 1)
