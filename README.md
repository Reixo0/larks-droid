# LarksDroid

Runs Android apps as separate Linux windows. Android's own userspace runs on
your Linux kernel in its own namespaces: no virtual machine and no emulator.
Each app gets its own Wayland window with GPU acceleration.

> [!NOTE]
> This README is a placeholder. This version is developed and tested on the
> RedMagic 11 Pro (aarch64, Fedora) with [Larks](https://github.com/Reixo0/larks).
> For x86_64 or Arch Linux, see the original project,
> [Droidloom](https://github.com/denialwm/droidloom).

## What's in it

- One window per Android app, with app icons in your launcher.
- Clipboard, notifications and shared folders between Android and Linux.
- Sound through PipeWire; the microphone stays off until you allow it.
- Your compositor's keyboard in Android's text fields.
- Camera, GPS, sensors and game controllers on the RedMagic 11 Pro.

## Install

On the RedMagic 11 Pro, follow
[nx809j-mainline](https://github.com/Reixo0/nx809j-mainline). Builds are on the
[releases page](https://github.com/Reixo0/larks-droid/releases).

Google apps are not included.

## Use

```console
larksdroidctl start
larksdroidctl applications
larksdroidctl install ~/Downloads/app.apk
larksdroidctl logs com.example.app -n 500
larksdroidctl crashes
larksdroidctl backup ~/android-backup.tar.zst
larksdroidctl stop
```

`install` updates an app that is already installed and keeps its data. `backup`
writes all of Android's storage to one file, and
`sudo larksdroidctl restore FILE` puts it back.

## Documentation

[All guides](docs/README.md) · [Building](docs/BUILDING.md) ·
[Desktop integration](docs/desktop-integration.md) ·
[Protocols for compositors](docs/contracts) ·
[Known issues](docs/KNOWN_ISSUES.md)

Some guides date from before the fork. In particular,
[docs/INSTALL.md](docs/INSTALL.md) still describes Droidloom's own packages.

## Credits

LarksDroid started as a fork of
[Droidloom](https://github.com/denialwm/droidloom) by Doctor Logix, and much of
its foundation is their work. It is now developed separately: please report
problems with LarksDroid to
[nx809j-mainline](https://github.com/Reixo0/nx809j-mainline/issues),
not to Droidloom.

## License

The original code is [GPL-3.0-or-later](LICENSE), the same as Droidloom
([full text](LICENSES/GPL-3.0-or-later.txt)). Third-party parts keep their own
licenses, see [THIRD_PARTY.md](THIRD_PARTY.md).
