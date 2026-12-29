# Lynceus

> *Lynceus* (Λυγκεύς) — the lynx-eyed Argonaut, who had the sharpest eyes of all people. He was the
> lookout of the *Argo*, and is said to have seen through trees, rock and the earth itself.

An image viewer for Windows that is there at once and opens practically everything: photos from
phones and cameras, HEIC, AVIF, JPEG XL, RAW, SVG, Photoshop files, animated GIFs. One 22 MB
executable, no installer, no runtime, no codecs to look for.

<img src="docs/lynceus.png" alt="The Lynceus window: a photo of hills in the evening, with its name, dimensions, format and size in the title bar next to a few buttons" width="780">

## Install

[Download `lynceus.exe`](https://github.com/rA9-001/Lynceus/releases/latest), put it wherever you
want it to live, and run it. Drop a picture or a folder onto it, or press `Ctrl+O`.

To open pictures with a double-click, choose **Open pictures with Lynceus** in the menu `…`. Windows
then shows its settings, where you pick Lynceus for the types you want: it does not let programs
decide that themselves. The same entry takes everything back. This needs no administrator rights and
changes nothing for other users of the PC.

SmartScreen warns about the download because the binary is not code-signed — *More info → Run
anyway*, or build it yourself.

## Use

| | |
| --- | --- |
| `←` `→`, `Shift` + mouse wheel, side buttons of the mouse | Previous and next picture in the folder |
| `Home` `End` | First and last picture |
| Mouse wheel, `+` `-` | Zoom, with the wheel where the mouse is |
| Double-click | Real size, and back to the whole picture |
| `1` / `0` | Real size / as large as the window |
| Dragging, `↑` `↓`, `Ctrl+←` `Ctrl+→` | Move a picture that is larger than the window |
| `F` or `Enter`, `Esc` | Full screen, and out of it |
| `F5` | Slideshow |
| `I` | Information: date, camera, lens, exposure, place |
| `R` `L` `H` `V` | Rotate right and left, flip horizontally and vertically |
| `Space` / `.` | Pause an animation / go on by one frame |
| `Page Up` `Page Down` | Pages of a TIFF, sizes of an icon |
| `Ctrl+C` `Ctrl+V` `Ctrl+Shift+C` | Copy the picture, paste one, copy the path |
| `Ctrl+S` | Save a copy as PNG, JPEG, TIFF or BMP, rotated the way you see it |
| `Ctrl+P` | Print |
| `Del` | Move the file to the recycle bin |

Rotating only changes what you see, not the file.

The window starts maximised. If you would rather have it the size you last gave it, turn off
**Always start maximised** in the menu `…` under **Settings**.

Pictures follow each other in the order the Windows Explorer has when it sorts by name. Lynceus is
in English or German, dark or light, like your Windows.

## Formats

| | |
| --- | --- |
| Photos | JPEG, HEIC and HEIF, AVIF, JPEG XL, WebP, JPEG 2000, JPEG XR, TIFF |
| Camera RAW | 3FR, ARW, CR2, CR3, CRW, DCR, DNG, ERF, FFF, IIQ, KDC, MEF, MOS, MRW, NEF, NRW, ORF, PEF, RAF, RW2, RWL, SR2, SRF, SRW, X3F |
| Animations | GIF, APNG, animated WebP, AVIF and JPEG XL |
| Graphics | PNG, BMP, ICO, CUR, ICNS, TGA, PCX, QOI, SGI, DDS, farbfeld |
| Drawings | SVG and SVGZ, WMF, EMF. They stay sharp at any size |
| From other programs | Photoshop (PSD, PSB), Krita (KRA), OpenRaster (ORA) |
| High dynamic range | OpenEXR, Radiance HDR, PFM, and HDR photos in AVIF, HEIC and JPEG XL |
| From the old days | PBM, PGM, PPM, PAM, XBM, XPM, WBMP, OTB |

What a file is gets decided by its content, so a JPEG that is called `.png` opens as well. If you
have installed a codec for something else in Windows, Lynceus uses it.

Colours are right: the profile of a picture is converted to sRGB, and so are the wide colours of
phones.

## What it costs

With a photo of 12 megapixels, maximised on a Full HD screen, on Windows 11 with an i9-10850K:

| | |
| --- | --- |
| From starting the program until the photo is on display, as a JPEG | 0.11 s |
| The same photo as PNG, AVIF, WebP | 0.16 s, 0.19 s, 0.32 s |
| From pressing `→` until the next photo is on display | 0.01 s |
| Memory (private) with one photo, of which the photo itself takes 47 MB | 80 MB |
| Memory while going through a folder of them | 155 MB |
| Memory without a picture | 12 MB |

While nothing happens, Lynceus takes no processor time at all. Repeat the measurement on your own
PC, and with other viewers, with [`docs/measure.ps1`](docs/measure.ps1).

[How it works](docs/internals.md)

## Limitations

- It is a viewer. It does not edit, sort or manage pictures.
- HDR pictures are shown with the brightness of a normal display, and colours beyond sRGB are cut
  off.
- A RAW file is shown as the photo the camera has put into it. Only if there is none, or a small
  one, the data of the sensor is developed, and that looks plainer than in a program made for it.
- Of Photoshop files, one sees the finished picture that Photoshop saves with them, not the layers.
  Without *Maximize Compatibility* there is none.
- Animated cursors (ANI), GIMP files (XCF) and comic archives (CBZ) do not open.
- Text in an SVG needs its font to be installed.
- Screen readers can only read the title of the window.

## Building

Needs [Rust](https://rustup.rs) with its default toolchain for Windows (MSVC).

```
cargo build --release      ->  target\release\lynceus.exe
cargo test
```

## Docs

[How it works](docs/internals.md) — opening, colours, drawing, memory, file types.

## License

MIT. See [LICENSE](LICENSE). The libraries in the executable have [licenses of their
own](docs/licenses.md), all of them permissive.
