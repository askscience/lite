# Changelog

The versions of Lite's packages, newest first. Made by `scripts/release/changelog.py` from the notes
of each package (`apps/<app>/store/changes.json`); the same list is on <https://liteaura.eu/changelog/>.

## 29 December 2026

### Chat 0.3.4

- Neutrino 2, the new local model of Settings > Assistant, starts when you write to it and stops when it is not used.

### Chat 0.3.3

- Models on this computer answer much sooner when a chat uses several apps: they no longer read the whole conversation again each time one is opened.

### Settings 0.4.4

- Assistant: Neutrino 2 is a second local model beside Qwen4, for graphics cards with 8 GB of their own. It downloads by itself; one of the two runs at a time.

### Lite UI 0.1.5

- Fix: long lines in a block of code no longer run past its edge.

## 28 December 2026

### Calendar 0.3.6

- An export asked by the assistant never replaces a file, and the password of an online calendar only goes to its own server, encrypted.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Capture 0.3.7

- Warnings have their colour back.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Chat 0.3.2

- Allow for this chat now counts for one tool, not for all of them.
- It asks before opening an address that nobody gave it, once it has read your own things, and its questions show the whole command.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Contacts 0.3.1

- The password of an online address book only goes to its own server, encrypted.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Feeds 0.3.0

- What a feed names, and where a server sends on, can no longer reach this computer or the home network. The feeds you added at home go on working.

### Feeds 0.2.9

- An export asked by the assistant never replaces a file.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Files 0.3.8

- Fix: when a folder changed while a file was held, another file could be dragged.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Impress 0.2.5

- Fix: deleting a slide while dragging it closed the app.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Mail 0.4.0

- Messages look the way their senders made them: layout, colours, buttons and columns.
- Pictures inside a message are shown in their place; pictures from the web still wait for your choice.
- The earlier messages of a conversation look as they were sent too.
- Messages are laid out in a closed process that cannot reach your files, your passwords or the network.

### Session 0.2.5

- On systems without logind, the session checks that its private folder is really its own.

### Store 0.2.6

- The assistant always asks before it installs or updates an app.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Studio 0.3.4

- Fix: shortening a very short clip from its start closed the app.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Terminal 0.2.5

- Pasted text can no longer press keys such as Ctrl+C.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Lite UI 0.1.4

- Fixes: the file chooser closed the app when going up a folder, very large or broken pictures and fonts could fill the memory, charts with extreme numbers, dragging and copying to a program that hangs.
- A drawing no longer reads other files, and a question shows the whole command it asks about.

### Videos 0.2.8

- Going back no longer stops the video: it goes on in a small box in a corner while you browse or search for others. Click it to return to the player, drag it to the corner you prefer.

### PDF 0.5.5, Reader 0.3.0

- Fix: selecting text in a narrow window closed the app.
- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

### Wallpaper 0.2.5, Top bar 0.2.5, Browser 0.5.3, Calc 0.2.3, Calculator 0.3.1, Clipboard 0.1.6, Clock 0.3.2, Dock 0.2.6, Editor 0.2.6, Installer 0.1.3, Keyboard 0.2.4, Launcher 0.2.4, Lock screen 0.1.7, Login screen 0.1.4, Mail 0.3.5, Monitor 0.2.8, Music 0.3.5, Notes 0.2.9, Notifications 0.2.1, Overview 0.1.6, Photos 0.3.7, Password request 0.2.3, Power menu 0.2.4, Quick menus 0.2.4, Recorder 0.2.2, Scan & Print 0.3.0, Screenshot 0.2.3, Settings 0.4.3, Tasks 0.3.2, Theme 0.2.4, Touch Bar 0.1.1, Traveler 0.3.2, Videos 0.2.7, Widgets 0.2.4, Word 0.2.8

- Fixes from a full review of Lite's shared library: windows no longer close or hang in rare cases, and holding Space no longer answers a question by itself.

## 27 December 2026

### Boot menu 0.1.0

- A boot menu with Lite's look and an icon for every system.
- A splash screen while the computer starts, also when it asks the password of an encrypted disk.

### Browser 0.5.2

- Its menus reach the Touch Bar too.

### Chat 0.3.1

- The Touch Bar shows the assistant's state and what it hears.

### Dock 0.2.5

- The pause button is on the cover, round and as large as an icon.

### Icons 0.1.3

- New icons for Studio's SynthMe and WaveMe.

### Impress 0.2.4

- Turning slides takes about half the time on a small computer.

### Installer 0.1.2

- On computers without a T2 chip the Touch Bar's program is taken off.

### Installer 0.1.1

- Disks with the old partition table (MBR) are accepted, on the whole disk.
- Macs with the T2 chip keep their own kernel and settings; other computers do not get them.
- The installed system starts with Lite's menu and splash.
- The new account cannot read the keyboard behind the desktop's back.

### Lock screen 0.1.6

- While the screen is locked the Touch Bar shows nothing of yours.

### Music 0.3.4

- What plays shows on the Touch Bar too.

### Session 0.2.4

- The touchpad no longer stops while you type; Settings can turn that protection on again.

### Session 0.2.3

- Starts the Touch Bar on the Macs that have one.

### Settings 0.4.2

- Voice: Faster Whisper among the engines that listen, with its Tiny and Small models to download, choose and remove.

### Settings 0.4.0

- A new window: six pages in a strip at the top, an Overview of the computer, and cards in two columns where there is room.
- The Overview has the switches of Wi-Fi, Bluetooth and the assistant, the volume and its output, the screen's light, the theme, updates and sync.
- Themes, backgrounds and icons are chosen from their pictures, and the window takes the color of the wallpaper.

### Store 0.2.5

- The home page scrolls more smoothly: the apps to show are looked for once, not at each frame.

### Store 0.2.4

- Screenshots are sharp: the large view shows the full picture, and every picture and icon is drawn at the resolution of the screen, also scaled to 125, 150 and 200 %.
- Icons and screenshots of the distribution's apps are back on Debian, where the server has moved them, and come much faster.
- Pictures that change, or that the network failed, are fetched again.

### Studio 0.3.3

- The touchpad works while you play Studio's keyboard with the computer's keys.

### Studio 0.3.2

- SynthMe and WaveMe are new: the curves, the filter and the envelopes are dragged with the mouse, LFOs go onto a knob, and the instrument is the one the track plays, records and automates.
- WaveMe plays chords, has macros and six ready patches; its envelope now shapes the sound that goes through it.
- A keyboard at the foot of the window, played with the computer's letters, the mouse or a finger.
- Note effects: arpeggiator, chords, strum, scale, echo and shape.
- A rectangle selects several clips or notes, to move, copy or delete them; notes are copied and pasted from one instrument to another.
- Every sound of the drum machine has its own knobs, effects, level and pan.
- The note editor's grid goes from 1/4 to 1/64, with triplets, for drums too.

### Macs with the T2 chip 0.1.1

- Brings Lite's own Touch Bar.

### Macs with the T2 chip 0.1.0

- MacBook Pro 16" (2019): the speakers sound as Apple tuned them, and the screen runs on the Intel graphics so that the Radeon rests.
- Every Mac with the T2 chip: sound that comes back by itself when it starts mute, steadier Bluetooth sound, a Touch Bar that comes back after sleep.

### Lite UI 0.1.3

- Pictures that already have the size they are shown at are copied, not scaled again: slides, thumbnails and previews scroll with less work.
- The marks of a ruler are sharp.

### Lite UI 0.1.2

- The Touch Bar's panel, keys and touches.
- A rectangle drawn with the mouse, to select many things at once.
- A piano to play with the mouse, a finger or the computer's keys.
- Two bars can follow a window's menus at once.
- Switches give their label to assistive programs, and an open dialog hides what is behind it from them.
- The interface with the apps changed: every app has a new version.

### Videos 0.2.6

- The film that plays shows on the dock, with its picture and the pause button; the media keys work too.

### Voice 0.1.8

- Faster Whisper listens on this computer, in every language of Lite but Irish.

### Word 0.2.7

- Scrolling a long document asks less of the processor.

### Wallpaper 0.2.4, Top bar 0.2.4, Calc 0.2.2, Calculator 0.3.0, Calendar 0.3.5, Capture 0.3.6, Clipboard 0.1.5, Clock 0.3.1, Contacts 0.3.0, Dock 0.2.4, Editor 0.2.5, Feeds 0.2.8, Files 0.3.7, Impress 0.2.3, Keyboard 0.2.3, Launcher 0.2.3, Login screen 0.1.3, Mail 0.3.4, Monitor 0.2.7, Notes 0.2.8, Notifications 0.2.0, Overview 0.1.5, PDF 0.5.4, Photos 0.3.6, Password request 0.2.2, Power menu 0.2.3, Quick menus 0.2.3, Reader 0.2.9, Recorder 0.2.1, Scan & Print 0.2.9, Screenshot 0.2.2, Settings 0.4.1, Store 0.2.3, Studio 0.3.1, Tasks 0.3.1, Terminal 0.2.4, Theme 0.2.3, Traveler 0.3.1, Videos 0.2.5, Widgets 0.2.3, Word 0.2.6

- Made for the new version of Lite's shared library, with switches that assistive programs can name.

## 26 December 2026

### Chat 0.3.0

- Draws pictures on request and shows them in the chat: with a model on this computer, a server of your own, or a service (OpenAI, Google, FLUX, Recraft, MiniMax). Choose who draws in Settings, Assistant, Images.
- Changes a picture you attach or one drawn before; the original stays as it is.
- A paid service asks first and says the price. Pictures are saved in Pictures, Generated.

### Chat 0.2.4

- The box where you write is no longer painted again at every step of a scroll.
- Scrolling asks less of the processor, also on screens scaled to 125, 150 and 175 %.
- The mouse goes on working after a touch on the screen; small touchpad moves no longer jump in menus and knobs.
- In one-line fields, Ctrl with the arrows, Backspace and Delete goes by words.

### Feeds 0.2.7

- Pictures are made once, at the size of the screen: opening and scrolling the news is lighter.
- Scrolling asks less of the processor, also on screens scaled to 125, 150 and 175 %.
- The mouse goes on working after a touch on the screen; small touchpad moves no longer jump in menus and knobs.
- In one-line fields, Ctrl with the arrows, Backspace and Delete goes by words.

### PDF 0.5.3

- Pages made ahead are kept while scrolling.
- Scrolling asks less of the processor, also on screens scaled to 125, 150 and 175 %.
- The mouse goes on working after a touch on the screen; small touchpad moves no longer jump in menus and knobs.
- In one-line fields, Ctrl with the arrows, Backspace and Delete goes by words.

### Settings 0.3.0

- Assistant has an Images part: who draws the pictures asked for in the chat. Z-Image Turbo and Qwen-Image 2.1 Turbo download from there, in four sizes, on any distribution.

### Studio 0.3.0

- CLAP and VST3 plug-ins, effects and instruments, with Studio's knobs. Each runs in a process of its own: if it stops, the music goes on.
- Recording from a MIDI keyboard and from the microphone.
- Opens MP3, FLAC, OGG, Opus, M4A, AIFF and MIDI files; exports FLAC, MP3, Ogg, Opus and MIDI too.
- Audio clips follow the project's tempo and change pitch; a sampler plays a sound over the keys or in slices.
- Modulators on any knob: LFO, steps, envelope, follower.
- Track groups, sends to them, compressor and gate that listen to another track.
- Equalizer with a curve and a live spectrum, gate, de-esser, convolution reverb.
- A knob changes the whole track; one clip alone from its right-click menu. Automation lines hide one by one.

### Touch Bar 0.1.0

- The Touch Bar of a MacBook Pro as a part of Lite: apps, the controls of the window in use, what plays, light, sound, battery and clock, in your accent.
- Hold Fn for F1 to F12.

### Lite UI 0.1.1

- Scrolling asks less of the processor, also on screens scaled to 125, 150 and 175 %.
- The mouse goes on working after a touch on the screen; small touchpad moves no longer jump in menus and knobs.
- In one-line fields, Ctrl with the arrows, Backspace and Delete goes by words.
- A finger moves knobs, faders and maps; the first arrow key in a menu opened with the mouse counts.
- The interface with the apps changed: every app has a new version.

### Calc 0.2.1, Calendar 0.3.4, Clock 0.3.0, Contacts 0.2.9, Editor 0.2.4, Files 0.3.6, Impress 0.2.2, Mail 0.3.3, Monitor 0.2.6, Music 0.3.3, Notes 0.2.7, Photos 0.3.5, Reader 0.2.8, Recorder 0.2.0, Settings 0.2.4, Store 0.2.2, Tasks 0.3.0, Videos 0.2.4, Word 0.2.5

- Scrolling asks less of the processor, also on screens scaled to 125, 150 and 175 %.
- The mouse goes on working after a touch on the screen; small touchpad moves no longer jump in menus and knobs.
- In one-line fields, Ctrl with the arrows, Backspace and Delete goes by words.

### Wallpaper 0.2.3, Top bar 0.2.3, Calculator 0.2.9, Capture 0.3.5, Clipboard 0.1.4, Dock 0.2.3, Keyboard 0.2.2, Launcher 0.2.2, Lock screen 0.1.5, Login screen 0.1.2, Notifications 0.1.9, Overview 0.1.4, Password request 0.2.1, Power menu 0.2.2, Quick menus 0.2.2, Scan & Print 0.2.8, Screenshot 0.2.1, Terminal 0.2.3, Theme 0.2.2, Traveler 0.3.0, Widgets 0.2.2

- Made for Lite UI 0.1.1, with its corrections to mouse, touch and scrolling.

## 25 December 2026

### Wallpaper 0.2.1

- The desktop's menu blurs what is under it when the blur is on.

### Top bar 0.2.1

- Over a full screen window, hold the pointer at the top edge: the bar comes and the window moves below it.
- With the blur on, the bar's menus are frosted glass too.

### Browser 0.5.1

- The toolbar no longer stays black until the window is resized.
- Menus blur what is under them when the blur is on.

### Chat 0.2.3

- Starts the local model (Qwen4 on Strata) installed from Settings, on any distribution.

### Chat 0.2.1

- Attached files show as previews, both before sending and in the chat.
- Models that can see pictures now receive them; every model gets the file's path.
- The file chooser shows thumbnails of pictures and PDFs, and a preview of the selected file.
- On touch screens: tap, long press for the menu, and scrolling with a finger.

### Clock 0.2.8

- No more crash when Clock is opened just after the assistant set an alarm.

### Dock 0.2.1

- Over a full screen window, the dock comes when the pointer touches the bottom edge.

### Installer 0.1.0

- First version: puts Lite on a disk from the live USB stick, on the whole disk, in free space or in one partition.

### Notifications 0.1.7

- The updates notification follows what gets installed, also from a terminal.

### PDF 0.5.2

- Pages are drawn in the right place while you scroll past their top.
- Scrolling a document uses less processor.
- Uses the Lite UI library shared by all apps: a smaller download.

### Session 0.2.2

- The desktop and the login screen start with NVIDIA's own driver too.

### Session 0.2.1

- A window takes the focus on a click, not when the pointer passes over it.
- With the blur on, the desktop's menu and the bar's menus are blurred too.

### Settings 0.2.3

- The local model (Qwen4 on Strata) installs from Assistant, on any distribution with a supported Radeon and without a password.
- The AI chosen while installing Lite is set up at the first sign-in: Settings opens on the Assistant and shows the downloads.

### Store 0.2.0

- The updates notification goes away, or is corrected, as soon as the updates are installed, also from a terminal.
- Packages the system holds back are no longer offered as updates.
- The updates page reads again what is installed when you come back to it.

### Studio 0.2.6

- Opens on an empty project; new tracks and clips are empty.
- Save, export and errors are announced; Undo and Redo are always on the bar.
- Clips of a track no longer overlap; Del in the editor removes only the note.
- Uses the Lite UI library shared by all apps: a smaller download.

### Lite UI 0.1.0

- The library Lite's apps draw with is a package of its own: a correction to it updates this package alone.
- Page views scroll by moving what is on screen, and pictures past the top are drawn in the right place.

### Videos 0.2.1

- In full screen the buttons of the control bar work again.
- The wheel over the subtitles or speed menu scrolls the list instead of changing the volume.

### Videos 0.2.0

- Home shows that it is loading instead of saying there is nothing to show.

### Word 0.2.4

- Scrolling a document uses much less processor.
- The ruler at the side measures the page you are reading.
- Uses the Lite UI library shared by all apps: a smaller download.

### Calc 0.1.9, Calendar 0.3.2, Capture 0.3.3, Contacts 0.2.7, Editor 0.2.2, Feeds 0.2.5, Impress 0.2.0, Mail 0.3.1, Music 0.3.1, Notes 0.2.5, PDF 0.5.1, Photos 0.3.3, Reader 0.2.6, Settings 0.2.1, Videos 0.2.2, Word 0.2.3

- The file chooser shows thumbnails of pictures and PDFs, and a preview of the selected file.
- On touch screens: tap, long press for the menu, and scrolling with a finger.

### Wallpaper 0.2.2, Top bar 0.2.2, Calc 0.2.0, Calculator 0.2.8, Calendar 0.3.3, Capture 0.3.4, Chat 0.2.2, Clipboard 0.1.3, Clock 0.2.9, Contacts 0.2.8, Dock 0.2.2, Editor 0.2.3, Feeds 0.2.6, Files 0.3.5, Impress 0.2.1, Keyboard 0.2.1, Launcher 0.2.1, Lock screen 0.1.4, Login screen 0.1.1, Mail 0.3.2, Monitor 0.2.5, Music 0.3.2, Notes 0.2.6, Notifications 0.1.8, Overview 0.1.3, Photos 0.3.4, Password request 0.2.0, Power menu 0.2.1, Quick menus 0.2.1, Reader 0.2.7, Recorder 0.1.9, Scan & Print 0.2.7, Screenshot 0.2.0, Settings 0.2.2, Store 0.2.1, Tasks 0.2.9, Terminal 0.2.2, Theme 0.2.1, Traveler 0.2.9, Videos 0.2.3, Widgets 0.2.1

- Uses the Lite UI library shared by all apps: a smaller download.

## 24 December 2026

### Lock screen 0.1.3

- The lock screen shares its layout with the new login screen.

### Music 0.3.0

- Home shows the track that is playing, with its picture.
- Larger pictures from Audius and Jamendo.

### Studio 0.2.5

- Automation lines from any knob with +, a cut tool, undo and redo.
- Devices on audio tracks and DJ effects in the clip launcher.
