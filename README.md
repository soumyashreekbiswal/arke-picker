# arke-picker

I wanted Open and Save boxes to use [Arke](https://github.com/Koimsurai/Arke) by [@Koimsurai](https://github.com/Koimsurai) instead of the plain Windows ones, so I made this. The idea came from [this issue](https://github.com/Koimsurai/Arke/issues/35), where people were asking for the same thing. It isn't part of Arke, just a small program that runs next to it.

![Arke open in place of a Save box, with a bar at the bottom for the file name, file type and buttons](preview.png)

When an app asks you to open or save something, Arke opens at the same folder with a bar along the bottom. Pick your file or type a name, press the button, and you're back in the app.

It's also really light. On my PC it sits at about 3 MB of memory in Task Manager and uses no CPU while it waits.

If it breaks for you, open an issue and tell me which app you were using.

## Setup

There's no download yet, so you have to build it. You need [Rust](https://rustup.rs).

```
cargo build --release
```

Copy `target\release\arke-picker.exe` into the folder where `arke.exe` is and open it. From then on it starts by itself when you sign in.

To turn it off, open it again and it'll ask. After that you can just delete the exe.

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

While a box is open it also listens for double clicks, Enter and Esc in Arke, so they pick the file or cancel instead of doing what they normally do there. It adds a scheduled task called "Arke Picker" so it can start when you sign in. It doesn't connect to the internet.

To try it without a real app, `examples/testdlg.rs` opens a test box:

```
cargo run --example testdlg -- save C:\Users\Public\Documents test.txt
```

## License

MIT
