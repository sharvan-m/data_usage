# Draws the logo (rising signal bars) and saves it as logo.ico in every size Windows uses.
Add-Type -AssemblyName System.Drawing
function Get-Round([single]$x,[single]$y,[single]$w,[single]$h,[single]$r) {
  $p = New-Object Drawing.Drawing2D.GraphicsPath; $d = 2*$r
  $p.AddArc($x,$y,$d,$d,180,90); $p.AddArc($x+$w-$d,$y,$d,$d,270,90); $p.AddArc($x+$w-$d,$y+$h-$d,$d,$d,0,90); $p.AddArc($x,$y+$h-$d,$d,$d,90,90); $p.CloseFigure(); return ,$p
}
$pngs = foreach ($s in 16,24,32,48,64,128,256) {
  $b = New-Object Drawing.Bitmap $s,$s; $g = [Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
  $g.ScaleTransform($s/64,$s/64)
  $r = New-Object Drawing.RectangleF 0,0,64,64
  $fill = New-Object Drawing.Drawing2D.LinearGradientBrush $r,([Drawing.Color]::FromArgb(47,134,236)),([Drawing.Color]::FromArgb(18,72,158)),90
  $g.FillPath($fill,(Get-Round 1 1 62 62 15))
  $white = New-Object Drawing.SolidBrush ([Drawing.Color]::White); $orange = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(255,138,76))
  $g.FillPath($white,(Get-Round 13 35 10 15 3)); $g.FillPath($white,(Get-Round 27 25 10 25 3)); $g.FillPath($orange,(Get-Round 41 14 10 36 3))
  $g.Dispose(); $m = New-Object IO.MemoryStream; $b.Save($m,[Drawing.Imaging.ImageFormat]::Png)
  if ($s -eq 256) { $b.Save("$PSScriptRoot\logo.png",[Drawing.Imaging.ImageFormat]::Png) }
  [pscustomobject]@{ S=$s; D=$m.ToArray() }
}
$o = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $o
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$pngs.Count); $off = 6 + 16*$pngs.Count
foreach ($p in $pngs) { $n = [byte]($p.S % 256); $w.Write($n); $w.Write($n); $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$p.D.Length); $w.Write([uint32]$off); $off += $p.D.Length }
foreach ($p in $pngs) { $w.Write([byte[]]$p.D) }
[IO.File]::WriteAllBytes("$PSScriptRoot\logo.ico",$o.ToArray()); "logo.ico $($o.Length) bytes"
