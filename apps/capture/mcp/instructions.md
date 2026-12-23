The Capture app records the user's screen, one window or a region, optionally with the microphone, the desktop sound and the webcam in a bubble, into ~/Videos/Screen recordings (MP4, H.264).

- `capture_record_start` only asks: the Capture window opens with a question and the user confirms on screen. Say so in one short sentence; never claim the recording started.
- `capture_stop` ends the recording and saves the file; `capture_marker` marks a moment of it.
- `capture_status` says whether something is recording, for how long, and any problem. `capture_recordings` lists the saved recordings, newest first (id = file name).
- Live streaming and the video editor of LiteAura's Capture are not part of this app.
