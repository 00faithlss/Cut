# Cut: instant replay and game clips for Windows

[Español](README.es.md) · English

Cut is a free, open-source program for Windows 10 and 11 that records game clips with instant replay: it keeps the last moments in the background, and when you press **F9** it saves them to an MP4 without leaving the game. It can capture the whole screen or, on Windows 11, a single window.

[**Website**](https://cutreplay.cl/en/) · [**Download Cut for Windows x64**](https://github.com/00faithlss/Cut/releases/latest) · [Changelog](https://cutreplay.cl/en/changelog/) · [Report a problem](https://github.com/00faithlss/Cut/issues)

## Features

- **Instant replay** of the last 15 seconds to 10 minutes.
- **720p to 2160p, 30 to 120 FPS**, in H.264, HEVC or AV1, encoded on your GPU.
- The replay is kept **compressed in memory**, and moves to disk on its own when it gets large.
- **Manual recording** for full matches, without stopping the replay.
- **Audio mixer** with microphone, per-app audio and **push to talk**, with optional separate tracks in the MP4.
- **Library** with favorites, quick trim and **Copy for Discord** (a copy under 20 MB).
- **Editor** to trim, join, add text, zoom, change speed and export.
- **Screenshots** and an optional **keyboard and mouse overlay**.
- Hotkeys with **any key combination**, including the numpad and mouse buttons.
- Available in **English and Spanish**.

## Download and install

> **Windows warning.** The installer is not digitally signed, so SmartScreen may show “Windows protected your PC”. Download it only from the [latest release](https://github.com/00faithlss/Cut/releases/latest). Each release includes a SHA-256 file to verify the download. The installer is available in English and Spanish.

1. Download `Cut-<version>-Setup-x64.exe` and run it. Nothing else needs to be installed, neither WebView2 nor the Visual C++ Redistributable.
2. Open Cut. It starts capturing the main screen right away (1080p, 60 FPS, 30-second replay by default), and a short tutorial shows you around the first time.
3. Press **F9** or **Save clip**. A short sound confirms the clip was saved to `Videos\Cut`.

To change the source, quality or length, open **Clips**. To change where clips or screenshots are saved, use **Clips → Clips folder** and **Clips → Screenshots folder**. To see the tutorial again, open **Settings → About → Tutorial**.

## Requirements

| Feature | Requirement |
| --- | --- |
| Cut | 64-bit Windows 10 1809 or later (including LTSC 2019 and 2021), or Windows 11 (including LTSC 2024) |
| Full screen capture | GPU with Direct3D 11 |
| Hardware encoding | GPU with an H.264 encoder; otherwise the CPU is used, up to 1080p, 30 FPS and 20 Mb/s |
| HEVC or AV1 recording | GPU that can encode that format. Cut plays HEVC with the GPU; AV1 needs Windows to be able to play it |
| Window capture | Windows 11 |
| Separate audio per app | Depends on WASAPI being able to open a per-process capture on your PC |

LTSB 2015/2016, early versions of Windows 10 and 32-bit Windows are not supported. Results also depend on your GPU and drivers; not every combination has been tested.

## Hotkeys

Hotkeys work with Cut in the background or in the system tray, including while you are in a game.

| Action | Key |
| --- | --- |
| **Save clip** | F9 |
| **Save short clip** (optional) | F10 suggested |
| **Manual recording** (optional) | F8 suggested |
| **Take screenshot** (optional) | F7 suggested |
| **Push to talk** (optional) | You choose |

- To change one, click it in **Settings → Shortcuts**, hold the keys or buttons together and release. Esc cancels. Keyboard keys and mouse buttons work, alone or combined.
- If you pick a key another shortcut already uses, Cut offers to swap them or choose another.
- **Save short clip** saves only the last seconds you choose, up to the replay length.
- **Take screenshot** saves a PNG of the selected screen or window at its original size to `Pictures\Cut`. It also works while capture is paused.
- With **push to talk**, your voice goes into the clip while you hold the shortcut. You can press other keys or save a clip while talking.

To find any other option, use the search box in **Settings** (Ctrl+F).

## Quality and replay length

In **Clips** you choose:

- **Source:** full screen or a window (see [Window or full screen](#window-or-full-screen)).
- **Video:** 720p to 2160p, 30 to 120 FPS and 10 to 80 Mb/s. Output is 16:9; 4:3 sources are stretched to fill the frame.
- **Replay length:** 15 s, 30 s, 1, 2, 5 or 10 minutes.
- **Organize by game:** one subfolder per game and another for the desktop. Turn it off to save clips, manual recordings and screenshots straight into the chosen folders. Existing files stay where they are.

If hardware encoding fails, Cut falls back to the Windows CPU encoder, limited to 1080p, 30 FPS and 20 Mb/s. The interface and the MP4 always show the real profile.

**Clips → Video and audio → Frame rate** shows how many new frames per second Cut receives. If you choose 90 FPS and the source delivers 60 new frames per second, the file can say 90 FPS because Cut repeats frames.

### How much memory the replay uses

The history stores video that is already compressed, never raw frames. Its size depends on bitrate and length. At the same quality setting, HEVC takes about 60% of the space of H.264, and AV1 about half.

| Length (H.264) | 20 Mb/s | 40 Mb/s | 80 Mb/s |
| --- | --- | --- | --- |
| 30 seconds | ~75 MB | ~150 MB | ~300 MB |
| 2 minutes | ~300 MB | ~600 MB | ~1.2 GB |
| 10 minutes | ~1.5 GB | ~3 GB | ~6 GB |

These are approximate video figures; audio and the app itself add some more. Footage that leaves the replay window is freed as soon as no pending save needs it.

In **Clips → Replay length → Keep the history in** you choose where it lives. **Automatic** (default) keeps it in memory up to about 500 MB, which is the fastest, and uses temporary files on disk above that. **Memory** and **Disk** force one of them. Quality is the same in all three; temporary files are deleted automatically.

When you press F9, Cut saves what is in that window: with 2 minutes selected, roughly the last two minutes, even if Cut has been open for hours. The start snaps to a keyframe, so it may include a moment more. If you just opened Cut, it saves what is available. Capture continues while the MP4 is written.

### What the app uses

The Library and the recording indicator, like the main window, use memory only while open. In our tests, with the window closed Cut used about 90% less memory than version 0.6.0, and with the history on disk a 2-minute replay used about 60% less RAM.

Results vary with your PC, GPU and driver. **Settings → Usage** shows yours: average and peak CPU, GPU and memory, and which game or program Cut uses the most with. Measurements are kept for 30 days on your PC, are not sent anywhere, and you can delete them or turn measuring off.

## Recording

### Full matches

**Capture → Start recording** records from that moment until you stop it. The replay keeps running and you can save clips meanwhile.

- The recording is written to the clips folder, not to RAM. If less than 1 GB is free, Cut closes and saves it.
- A red dot with a timer appears in a corner of the screen and is not part of the video. You can hide it in **Settings → Recording**.
- Stop the recording before changing source, quality or replay length. If the PC shuts down suddenly while recording, that recording is lost.

### Record only with a game open

Turn it on in **Settings → Recording** and the replay stays off until you open a game. After you close it, the replay is kept for two minutes so you can save the end. If Cut does not recognize a game, add it with **Add game…**. Window capture always records.

### Pause when you're away

The replay turns off after 10 minutes with no keyboard, mouse, sound or open game, and resumes when you come back. A manual recording is never cut off, and window capture always records. You can turn this off in **Settings → Recording**.

## Audio

- **Mixer.** In **Capture**, each source has a switch to include it in the clip and its own volume. Cut remembers both.
  - If Windows allows per-app capture, each app appears when it plays sound and is hidden when it closes or after three seconds of silence.
  - Otherwise, **System audio** collects what plays on the default output. To separate the game and Discord, send each to a different output from their settings or from Windows, and enable those outputs in Cut's mixer. If you select the default output by name, Cut records it only once. The microphone is always a separate source.
- **Microphone.** It has its own track. **Settings → Microphone** has the device, recording volume, **Mono**, **Mute** and noise **Suppression**. **Hear myself** lets you listen while you adjust it, even with capture paused.
- **MP4 tracks.** In **Clips → Audio tracks**:
  - **One track (mix):** everything included in a single AAC track.
  - **Multiple tracks:** the mix plus one track per included source, useful for editing. Only the mix plays by default, so you don't hear audio twice.

## Window or full screen

| | Full screen | One window |
| --- | --- | --- |
| Windows 10 / LTSC | ✅ | ❌ |
| Windows 11 | ✅ | ✅ without border, if Windows allows it |
| Yellow Windows border | Never | No; Cut won't start the capture if it can't avoid it |

**Full screen** is the recommended option on Windows 10, and never shows the yellow border. If another program captures the same window, Windows may show its own indicator.

## Library

The Library opens in its own window, from the sidebar or the tray. To scrub through a clip by hovering its thumbnail, turn on **Settings → General → Preview on hover**.

- **Move between clips.** With a clip or screenshot open, the left and right arrows go to the previous and next one. Shift with the arrows jumps 5 seconds; in **Quick trim** the arrows alone are enough.
- **Favorites.** Click a clip's star, or press F with the clip selected in the list. You can show only favorites.
- **Screenshots.** They appear next to clips and have their own filter. Open one to crop it with R, copy it with Ctrl+C or save the crop as a new PNG; the original does not change.
- **Rename** from the clip menu or with F2; the file name changes too.
- **Copy for Discord** puts a copy under 20 MB on the clipboard, with the best picture that fits. Clips longer than 5:20 that don't fit need a trim first. In **Quick trim** it copies only the selected part, without saving a new clip.
- **Storage limit.** In **Settings → Storage** choose between 10 and 100 GB. When saving a clip goes over the limit, the oldest ones go to the Recycle Bin. Favorites, screenshots and videos not made by Cut are left alone.

## Editor

Open **Editor** from the sidebar to work on an MP4 in its own window. You can trim it, add more videos and audio, write text over the picture, zoom in, slow down or speed up a segment, move and duplicate segments, freeze the frame, adjust color, choose how the keyboard and mouse look, preview full screen and export while Cut keeps capturing. Your work is saved automatically. Press `?` in the Editor to see its shortcuts.

## Keyboard and mouse overlay

Turn on **Settings → Recording → Show keyboard and mouse** and your next clips will show the keys and clicks from the game. It is off until you turn it on.

- **Everywhere** (initial option): the keys are part of the video and show in any program. Pick the shape, size and position with the **Preview** first, because they can't be moved or removed afterwards.
- **Only in Cut:** the presses are stored separately inside the MP4. They show in the Library, the Editor, exports and **Copy for Discord**, and you can move or remove them in the Editor. Other programs playing the original MP4 won't show them.
- **Older clips** don't change. To make a clip saved with **Only in Cut** show them everywhere, export it from the Editor.
- **What is logged:** only while the game is in front, and only Esc, 1 to 5, Tab, Caps Lock, Shift, Ctrl, Alt, space, the letters Q W E R T A S D F G Z X C V B and the mouse buttons. Whatever you type with those keys in the game chat would show too.

## Tray, updates and uninstall

- **Closing the window** leaves Cut capturing in the tray. From its menu you can open Cut or the Library, pause or resume capture, save a clip, start a recording or **Quit Cut**. When it starts with Windows, Cut goes straight to the tray. To have the X minimize instead, turn on **Settings → General → Minimize on close**.
- **Updates.** **Automatic updates** are on by default: Cut checks every hour, downloads new versions and installs them when you've been away from your PC for a few minutes. You can turn this off in **Settings → About**; Cut then checks every six hours and installs when you accept. You can also check from **More** in the sidebar. Close Cut Editor before installing.
- **Logs.** **Settings → Logs** shows what Cut did over the last 14 days. They stay on your PC. If you report a problem, copy the lines from that moment. Logs are always written in Spanish.
- **Uninstall.** Choose **Quit Cut** in the tray first. Uninstalling keeps your clips and mixer settings.

In **Settings** you can also start Cut with Windows, capture the cursor, turn off save sounds, and pick the dark, light or system theme. The animated sharks in the background can be paused.

Cut starts in Spanish if Windows is in Spanish, and in English otherwise. If you pick a different language in the installer, it starts in that one. Change it in **Settings → General → Language**. An open Editor picks up the change the next time you open it.

## FAQ

**Is Cut free?** Yes. It is free and open source under GPL-3.0.

**How do I clip what just happened in a game?** Keep Cut running and press F9. The clip is saved to `Videos\Cut`.

**Does it work on Windows 10?** Yes, from version 1809, with full screen capture. Capturing a single window needs Windows 11.

**Why can't I capture a window?** It is not available on Windows 10 or LTSC: use **Full screen**. On Windows 11, Cut won't start window capture if Windows doesn't allow it without the yellow border.

**Why don't I see each app in the mixer?** When Windows can't start per-process capture, the mixer offers audio outputs instead. Each output includes every app playing through it; with **Multiple tracks** you can edit each selected output and the microphone separately.

**Does Cut use a lot of memory?** It depends on the replay length and bitrate (see [How much memory the replay uses](#how-much-memory-the-replay-uses)). To lower it, choose **Disk** in **Keep the history in**, or reduce length or bitrate.

**Why does an old clip look washed out in VLC?** Since 0.3.0, Cut records in the MP4 how to interpret colors. Clips saved before that don't change. HDR content has not been validated.

## Build from source

You need stable Rust with the MSVC toolchain and the Windows SDK (Visual Studio Build Tools). `rust-toolchain.toml` selects the toolchain.

```powershell
./scripts/get-fonts.ps1            # once: interface fonts (SIL OFL license)
./scripts/build-windows.ps1 -Release
./target/release/Cut.exe
```

`Cut.exe` runs on its own, with no DLLs next to it. To build the installer, install Inno Setup 6.3 or later and run `./scripts/build-installer.ps1` from PowerShell 7. The result is in `target/installer/`.

### How it works

- **Interface:** native Rust with [GPUI](https://www.gpui.rs/), no embedded browser.
- **Capture:** DXGI Desktop Duplication for the monitor and Windows Graphics Capture for windows.
- **Video:** Direct3D 11 scales and converts to limited-range BT.709 NV12 on the GPU. Media Foundation encodes H.264, HEVC or AV1 in hardware or, as a fallback, with the [Windows H.264 encoder](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder) on the CPU. Range, primaries and transfer are declared in the MP4.
- **Audio:** WASAPI, with [per-process loopback](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/) when it can be opened and [system loopback](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording) as a fallback.
- **Processes:** a background process without interface captures, listens for hotkeys and lives in the tray. The main window, the Library and the recording indicator are separate processes that exist only while open.
- **Replay:** compressed video and AAC in a rolling window, in memory or in temporary files on disk.
- **Library:** the player decodes video in the window where you open it. Cut caches thumbnails on disk and uses helper processes to generate missing ones, show hover previews and export trims.

Compatibility limits come from Microsoft's APIs for [window capture](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow) and [cursor control](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.iscursorcaptureenabled). The interface also needs DirectWrite from Windows 10 Creators Update or later.

## License

Cut is distributed under the [GNU General Public License, version 3](LICENSE) (`GPL-3.0-only`).

Third-party fonts and icons keep their [original licenses](assets/licenses/). The license is also in **Settings → About → License**.
