# arke-picker

I wanted Open and Save boxes to use [Arke](https://github.com/Koimsurai/Arke) by [@Koimsurai](https://github.com/Koimsurai) instead of the plain Windows ones, so I made this. The idea came from [this issue](https://github.com/Koimsurai/Arke/issues/35), where people were asking for the same thing. It isn't part of Arke, just a small program that runs next to it.

![Arke open in place of a Save box, with a bar at the bottom for the file name, file type and buttons](preview.png)

When an app asks you to open or save something, Arke opens at the same folder with a bar along the bottom. Pick your file or type a name, press the button, and you're back in the app.

It's also really light. On my PC it sits at about 3 MB of memory in Task Manager and uses no CPU while it waits.

If it breaks for you, open an issue and tell me which app you were using.

## Setup

You need Windows 11 and [Arke](https://github.com/Koimsurai/Arke) installed first. Then get `arke-picker.exe` in one of these two ways.

### Option 1: Build it yourself

Good if you'd rather not run an exe from someone you don't know.

1. Install [Rust](https://rustup.rs) with the default options. If it asks to install Microsoft's C++ Build Tools, say yes, Rust needs them on Windows.
2. On this page, click **Code**, then **Download ZIP**, and extract it.
3. Open the extracted folder (the one with `Cargo.toml` in it), right-click an empty spot and choose **Open in Terminal**.
4. Run this and wait for it to finish:

   ```
   cargo build --release
   ```

5. Your `arke-picker.exe` is now in the `target\release` folder.

I've only built it on my own PC. If it doesn't build on yours, use option 2 and open an issue with the error.

### Option 2: Download the exe

Good if you don't want to install Rust. It's the same file I run on my PC.

1. Go to the [latest release](https://github.com/soumyashreekbiswal/arke-picker/releases/latest).
2. Under **Assets**, download `arke-picker.exe`.

The exe isn't signed, so Windows may show "Windows protected your PC" when you open it. If you're fine with running it, click **More info**, then **Run anyway**. If not, use option 1.

### Turn it on

1. Put `arke-picker.exe` in the folder where `arke.exe` is.
2. Open it once. A message tells you it's on.
3. Try it: open Notepad, press Ctrl+Shift+S, and Arke should come up instead of the Windows box.

From then on it starts by itself when you sign in.

To turn it off, open `arke-picker.exe` again and it'll ask. After that you can just delete it.

### Update

It doesn't update itself. To move to a newer version:

1. Open the `arke-picker.exe` you have now and say yes when it asks to switch off. Windows won't let you replace it while it's running.
2. Replace it with the new `arke-picker.exe`.
3. Open the new one once to turn it back on.

There are no settings to move over.

## What works

I use it on Windows 11 with Arke 0.15.2, and it works in the apps I use: Chromium browsers, Microsoft Office, VS Code, Notepad and MPC-HC.

I've tested opening one or many files, saving, replacing a file that's already there, picking folders and cancelling. I also checked that pressing Esc while you're searching or renaming something in Arke doesn't close the box on you.

If something does go wrong, you get the normal Windows box back, and you can turn the whole thing off whenever you want. If it doesn't work in one of your apps, let me know which one.

## Problems I know about

- Apps running as administrator still get the normal Windows box
- So do apps with very old file boxes, or their own save screen like the full-page one in Word

If you need something that's only in the original box, click **Windows box** on the bar and it comes back.

## How it works

The Windows box is still there, you just can't see it. The program makes it transparent and opens the same folder in Arke through its `--api`. When you pick a file, it puts the path into the hidden box and presses the button, so the app gets the file from Windows like it always does. Nothing gets injected into other apps, and if something fails the normal box shows up again.

While a box is open it also listens for double clicks, Enter and Esc in Arke, so they pick the file or cancel instead of doing what they normally do there. Arke's close button then only closes the box, and the folders you had open stay open. It adds a scheduled task called "Arke Picker" so it can start when you sign in. It doesn't connect to the internet.

To try it without a real app, `examples/testdlg.rs` opens a test box:

```
cargo run --example testdlg -- save C:\Users\Public\Documents test.txt
```

## Translations

The interface follows Windows' preferred display language and falls back to English. UI strings live in `locales/en.json` and `locales/zh-CN.json`; blank translations use the English text. Keep placeholders such as `{name}` and `{count}` when translating.

To preview a catalogue, set `ARKE_PICKER_LANG` to its locale tag (for example, `zh-CN`) before starting `arke-picker.exe`.

## License

MIT
