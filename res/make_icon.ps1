# Draws res/lynceus.ico: the eye of a lynx.
Add-Type -AssemblyName System.Drawing

function New-Brush($r, $g, $b) {
    New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb($r, $g, $b))
}

# The outline of an eye: two curves that meet in the corners. `lift` is how far the outer corner
# is above the inner one.
function New-Eye($size, $width, $height, $lift) {
    $left, $right = ((0.5 - $width / 2) * $size), ((0.5 + $width / 2) * $size)
    $top, $bottom = ((0.5 - $height) * $size), ((0.5 + $height) * $size)
    $low, $high = ((0.5 + $lift) * $size), ((0.5 - $lift) * $size)
    $third = 0.3 * $width * $size
    $eye = New-Object Drawing.Drawing2D.GraphicsPath
    $eye.AddBezier($left, $low, $left + $third, $top, $right - $third, $top, $right, $high)
    $eye.AddBezier($right, $high, $right - $third, $bottom, $left + $third, $bottom, $left, $low)
    $eye.CloseFigure()
    , $eye
}

$images = foreach ($size in 16, 20, 24, 32, 48, 256) {
    $bitmap = New-Object Drawing.Bitmap $size, $size
    $g = [Drawing.Graphics]::FromImage($bitmap)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'

    # A dark tile, so that the eye stands out on every background.
    $corner = 0.4 * $size
    $edge = $size - $corner
    $tile = New-Object Drawing.Drawing2D.GraphicsPath
    $tile.AddArc(0, 0, $corner, $corner, 180, 90)
    $tile.AddArc($edge, 0, $corner, $corner, 270, 90)
    $tile.AddArc($edge, $edge, $corner, $corner, 0, 90)
    $tile.AddArc(0, $edge, $corner, $corner, 90, 90)
    $tile.CloseFigure()
    $g.FillPath((New-Brush 30 30 38), $tile)

    # The light rim that a lynx has around its eyes, and the eye in it.
    $g.FillPath((New-Brush 240 236 224), (New-Eye $size 0.88 0.40 0.05))
    $eye = New-Eye $size 0.72 0.29 0.04
    $g.FillPath((New-Brush 30 30 38), $eye)

    # The iris, cut off by the lids. It is brighter around the pupil.
    $g.SetClip($eye)
    $radius = 0.235 * $size
    $iris = New-Object Drawing.Drawing2D.GraphicsPath
    $iris.AddEllipse($size / 2 - $radius, $size / 2 - $radius, 2 * $radius, 2 * $radius)
    $light = New-Object Drawing.Drawing2D.PathGradientBrush $iris
    $light.CenterColor = [Drawing.Color]::FromArgb(255, 214, 92)
    $light.SurroundColors = @([Drawing.Color]::FromArgb(222, 140, 24))
    $g.FillPath($light, $iris)
    $g.ResetClip()

    # The pupil of a cat in daylight.
    $width, $height = (0.115 * $size), (0.36 * $size)
    $pupil = New-Object Drawing.Drawing2D.GraphicsPath
    $pupil.AddEllipse(($size - $width) / 2, ($size - $height) / 2, $width, $height)
    $g.FillPath((New-Brush 24 22 26), $pupil)
    if ($size -ge 32) {
        $spark = 0.06 * $size
        $g.FillEllipse((New-Brush 255 250 236), 0.56 * $size, 0.37 * $size, $spark, $spark)
    }

    $stream = New-Object IO.MemoryStream
    $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bitmap.Dispose()
    , @($size, $stream.ToArray())
}

$out = New-Object IO.BinaryWriter ([IO.File]::Create("$PSScriptRoot\lynceus.ico"))
$out.Write([uint16]0); $out.Write([uint16]1); $out.Write([uint16]$images.Count)
$offset = 6 + 16 * $images.Count
foreach ($image in $images) {
    $size, $png = $image
    $out.Write([byte]($size % 256)); $out.Write([byte]($size % 256))
    $out.Write([byte]0); $out.Write([byte]0)
    $out.Write([uint16]1); $out.Write([uint16]32)
    $out.Write([uint32]$png.Length); $out.Write([uint32]$offset)
    $offset += $png.Length
}
foreach ($image in $images) { $out.Write([byte[]]$image[1]) }
$out.Close()
