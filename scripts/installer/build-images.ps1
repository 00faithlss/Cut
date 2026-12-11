using namespace System.Windows
using namespace System.Windows.Media
using namespace System.Windows.Media.Imaging

param([Parameter(Mandatory)][string]$Directory)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationCore

# Las mismas capas y colores que usa la marca de Cut en la interfaz.
$layers = [ordered]@{
    body = '#EDEDEA'
    shade = '#6B6B66'
    fin = '#EDEDEA'
    accent = '#FF5B14'
    eye = '#0A0A0A'
}

function Draw-CutMark($Canvas, $X, $Y, $Width) {
    $Canvas.PushTransform([TranslateTransform]::new($X, $Y))
    $Canvas.PushTransform([ScaleTransform]::new($Width / 256, $Width / 256))
    foreach ($layer in $layers.GetEnumerator()) {
        $path = Join-Path $PSScriptRoot "../../assets/icons/mark_$($layer.Key).svg"
        [xml]$svg = Get-Content -LiteralPath $path -Raw
        $Canvas.DrawGeometry([Brush]$layer.Value, $null, [Geometry]::Parse($svg.svg.path.d))
    }
    $Canvas.Pop()
    $Canvas.Pop()
}

# BMP de 24 bits para admitir también Inno Setup 6.3. Dibujar a triple
# resolución conserva los detalles en pantallas con escalado de Windows.
function Write-CutBitmap($Name, $Width, $Height, [scriptblock]$Draw) {
    $visual = [DrawingVisual]::new()
    $canvas = $visual.RenderOpen()
    $canvas.PushTransform([ScaleTransform]::new(3, 3))
    & $Draw $canvas
    $canvas.Pop()
    $canvas.Close()
    $bitmap = [RenderTargetBitmap]::new(($Width * 3), ($Height * 3), 96, 96, [PixelFormats]::Pbgra32)
    $bitmap.Render($visual)
    $encoder = [BmpBitmapEncoder]::new()
    $rgb = [FormatConvertedBitmap]::new($bitmap, [PixelFormats]::Bgr24, $null, 0)
    $encoder.Frames.Add([BitmapFrame]::Create($rgb))
    $file = [IO.File]::Create((Join-Path $Directory $Name))
    try { $encoder.Save($file) } finally { $file.Dispose() }
}

Write-CutBitmap 'cut-header.bmp' 64 64 {
    param($canvas)
    $canvas.DrawRectangle([Brushes]::White, $null, [Rect]::new(0, 0, 64, 64))
    $canvas.DrawRoundedRectangle([Brush]'#0A0A0B', $null, [Rect]::new(6, 6, 52, 52), 13, 13)
    Draw-CutMark $canvas 6 8 50
}

Write-CutBitmap 'cut-panel.bmp' 164 314 {
    param($canvas)
    $canvas.DrawRectangle([Brush]'#0A0A0B', $null, [Rect]::new(0, 0, 164, 314))
    Draw-CutMark $canvas 23 76 112
    $title = [FormattedText]::new('Cut', [Globalization.CultureInfo]::InvariantCulture,
        [FlowDirection]::LeftToRight, [Typeface]::new('Segoe UI Bold'), 29, [Brush]'#EDEDEA', 1)
    $canvas.DrawText($title, [Point]::new(((164 - $title.Width) / 2), 174))
    $wave = [Geometry]::Parse('M-8 286 C60 208 99 338 172 243')
    $colors = '#FF5B14', '#AB4015', '#733118', '#492311', '#2F1B13'
    for ($i = 0; $i -lt $colors.Count; $i++) {
        $canvas.PushTransform([TranslateTransform]::new(0, (9 * $i)))
        $canvas.DrawGeometry($null, [Pen]::new([Brush]$colors[$i], 1.5), $wave)
        $canvas.Pop()
    }
}
