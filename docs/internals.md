# How Lynceus works

## Speed

From starting the program until the window is complete, maximised on a Full HD screen, on Windows 11
with an i9-10850K, median of 5 rounds. The photo is the same one every time, with 12 megapixels:

| | |
| --- | --- |
| A tiny GIF | 62 ms |
| JPEG | 108 ms |
| PNG | 164 ms |
| AVIF | 192 ms |
| TIFF (LZW) | 267 ms |
| WebP | 316 ms |

About 60 ms of that is what Windows takes to start a process and show a window. The rest is
decoding.

- **The picture and the window do not wait for each other.** Reading and decoding the file begins
  before there is a window. When Windows is done with the window, most pictures are there.
- **The window appears with its picture in it**, and not empty. If a picture takes longer than
  150 ms, the window does not wait for it.
- **The next picture is there already.** As soon as one is on display, the neighbours in the folder
  are opened, first the one in the direction you are going. The one you came from is kept.
- **What nobody wants any more is not opened.** There is no queue: a request replaces the one
  before. Holding down an arrow key shows as many pictures as the PC can open, and stops where you
  let go.
- **Decoders use all cores** where the format allows it: the tiles of HEIC, AVIF and JPEG XL, the
  conversion of colours, and scaling.
- **Only what is visible is scaled**, and the result is kept until the picture, its place or its size
  changes.

## Opening

What a file is gets decided by its first bytes. The ending of its name only matters for the few
formats that have no beginning to recognise them by, such as TGA.

| Format | Read by |
| --- | --- |
| JPEG, PNG, GIF, WebP | `zune-jpeg`, `png`, `gif`, `image-webp` |
| AVIF, HEIC | Its own reader for the container, `rav1d` for AV1, `zune-heic` for HEVC |
| JPEG XL | `jxl`, by the authors of the format |
| JPEG 2000 | `hayro-jpeg2000` |
| Camera RAW | `flashraw` |
| SVG | `resvg` |
| BMP, TGA, QOI, PCX, OpenEXR, Radiance and other simple ones | `image`, `image-extras`, `dds` |
| PSD, ICNS, KRA, ORA | Its own readers |
| TIFF, ICO, JPEG XR, WMF, EMF | Windows |

All of the libraries are written in Rust and part of the executable. If one of them fails, or if a
format is unknown, Windows gets a try. That is how codecs that somebody has installed work too.

A picture from the internet is not to be trusted. A decoder that panics only leads to a message, and
a file that claims to be larger than the free memory is not opened.

## Colours

A window without colour management shows numbers, not colours. So all pictures become sRGB with 8
bits when they are opened:

- ICC profiles are applied, also those of CMYK pictures. A profile that is sRGB under another name
  is recognised, because converting it would take time and change nothing.
- The codes that AVIF, HEIC, JPEG XL and PNG have in place of a profile work the same way.
- HDR pictures have parts that are brighter than the white of a page. Their light is compressed so
  that highlights keep their shape instead of becoming one white area. How much depends on how
  bright the picture gets, and one that is not brighter than white stays as it is.

Pixels are premultiplied with their alpha from then on. Scaling a transparent picture without that
gives it a dark or light rim.

## Drawing

There is no UI framework, no web view and no graphics device that would have to be ready before
anything appears. The window is a piece of memory. Text comes from GDI, everything else is written
into it directly, and Windows copies it to the screen in one go, so that nothing flickers.

A picture that is made smaller goes through a Catmull-Rom filter, which looks at all the pixels that
end up in one. At 100 % it is copied, pixel by pixel. From 300 % on, pixels are shown as the squares
they are, because somebody who zooms in that far wants to see them.

Drawings are made for the size they are seen in. While you zoom in, the old one is enlarged, and a
sharp one follows from the background.

The title bar belongs to the program, but the frame still belongs to Windows. That is why snapping
to the edges, the layouts of Windows 11 and the shadow work like everywhere else.

## Animations

A thread per animation decodes the next frame while the current one is on display. If all of them
fit into 64 MB, they are decoded once and kept. Otherwise they are decoded again in every round, so
a long animation does not take gigabytes. A minimised window stops the animation.

Frames of 10 ms or less stay for 100 ms, like in every browser. GIFs that say so were made for that.

## Memory

- The picture on display takes four bytes per pixel, 47 MB for 12 megapixels.
- Neighbours are kept up to 256 MB, and dropped when the window is minimised.
- While nothing happens, every thread sleeps. There is no timer, except for an animation or a
  slideshow.

## File types

Everything is written to `HKEY_CURRENT_USER`: what Lynceus can open, and how to start it. Which
program a double-click starts is another thing. Windows protects that choice with a signature that
no other program may write, so the last step is yours. Types that nothing on the PC opens are free,
and Lynceus takes those itself.

`lynceus.exe --set-default` does the same without a window, for setting up a PC with a script.
`lynceus.exe --remove` takes everything out of the registry. What is left then is
`%AppData%\Lynceus\settings.txt`, with the language, whether windows start maximised, whether the
panel is open, and where the window was.

## Measuring

[`docs/measure.ps1`](measure.ps1) opens a picture in as many viewers as you like, in turns, and
measures them all the same way.

`LYNCEUS_PROFILE` names a folder for the settings, to try something without touching the real ones.

`LYNCEUS_PICTURES` names a folder with pictures for `cargo test --release corpus -- --ignored
--nocapture`. It opens every one of them and says how long that took. If `LYNCEUS_THUMBNAILS` names
another folder, it puts a small copy of each picture there, to look at.
