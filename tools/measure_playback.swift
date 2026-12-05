// Plays an address with AVPlayer (AVFoundation, what QuickTime Player uses),
// without a window, and prints what a viewer would have seen as one line of
// JSON: how long until the first video frame, and how often and for how long
// playback stopped to wait for data.
//
//   swift tools/measure_playback.swift <address> [seconds to play, default 20] [start at second]
//
// With a start position the player seeks there before it plays: the first
// frame is then the frame at that position.
//
// Used by examples/watch_bench.rs for the numbers in
// docs/engineering/m2/WATCH_WHILE_DOWNLOADING.md.

import AVFoundation
import Foundation

let arguments = CommandLine.arguments
guard arguments.count >= 2, let url = URL(string: arguments[1]) else {
    print("usage: measure_playback.swift <address> [seconds] [start at second]")
    exit(2)
}
let seconds = arguments.count > 2 ? (Double(arguments[2]) ?? 20) : 20
let startAt = arguments.count > 3 ? (Double(arguments[3]) ?? 0) : 0

let item = AVPlayerItem(url: url)
let frames = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
item.add(frames)
let player = AVPlayer(playerItem: item)

let start = Date()
var ready: Double? = nil
var firstFrame: Double? = nil
var stallEvents = 0
var waitingSince: Date? = nil
var waited = 0.0
var failure: String? = nil

NotificationCenter.default.addObserver(
    forName: .AVPlayerItemPlaybackStalled, object: item, queue: .main
) { _ in stallEvents += 1 }

if startAt > 0 {
    player.seek(
        to: CMTime(seconds: startAt, preferredTimescale: 600),
        toleranceBefore: .zero, toleranceAfter: .zero)
}
player.play()
let timer = Timer(timeInterval: 0.01, repeats: true) { _ in
    let now = Date().timeIntervalSince(start)
    if item.status == .failed {
        failure = item.error?.localizedDescription ?? "the item failed"
        CFRunLoopStop(CFRunLoopGetMain())
        return
    }
    if ready == nil && item.status == .readyToPlay { ready = now }
    if firstFrame == nil {
        let at = item.currentTime()
        if frames.hasNewPixelBuffer(forItemTime: at),
            frames.copyPixelBuffer(forItemTime: at, itemTimeForDisplay: nil) != nil
        {
            firstFrame = now
        }
    } else if player.timeControlStatus == .waitingToPlayAtSpecifiedRate {
        // After the first frame, waiting is what a viewer calls buffering.
        if waitingSince == nil { waitingSince = Date() }
    } else if let since = waitingSince {
        waited += Date().timeIntervalSince(since)
        waitingSince = nil
    }
    if now >= seconds { CFRunLoopStop(CFRunLoopGetMain()) }
}
RunLoop.main.add(timer, forMode: .common)
CFRunLoopRun()
if let since = waitingSince { waited += Date().timeIntervalSince(since) }

func number(_ value: Double?) -> String {
    guard let value = value, value.isFinite else { return "null" }
    return String(format: "%.3f", value)
}
let played = CMTimeGetSeconds(player.currentTime()) - startAt
let error = failure.map { "\"\($0.replacingOccurrences(of: "\"", with: "'"))\"" } ?? "null"
print(
    "{\"ready_s\":\(number(ready)),\"first_frame_s\":\(number(firstFrame)),"
        + "\"stall_events\":\(stallEvents),\"rebuffering_s\":\(number(waited)),"
        + "\"played_s\":\(number(played)),\"wall_s\":\(number(Date().timeIntervalSince(start))),"
        + "\"error\":\(error)}"
)
exit(failure == nil ? 0 : 1)
