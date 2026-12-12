param([string]$OutDir)
Add-Type -AssemblyName PresentationFramework,PresentationCore,WindowsBase
# Same shapes as Still.svg, drawn by WPF so PNG/ICO match the vector exactly.
$xaml=@'
<Canvas xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" Width="1024" Height="1024">
 <Rectangle Canvas.Left="100" Canvas.Top="100" Width="824" Height="824" RadiusX="185" RadiusY="185">
  <Rectangle.Fill><LinearGradientBrush StartPoint="0,0" EndPoint="0,1"><GradientStop Offset="0" Color="#6ED4FF"/><GradientStop Offset="1" Color="#0A64F0"/></LinearGradientBrush></Rectangle.Fill>
  <Rectangle.Effect><DropShadowEffect Color="#0B2A66" Opacity="0.28" BlurRadius="40" ShadowDepth="14" Direction="270"/></Rectangle.Effect>
 </Rectangle>
 <Rectangle Canvas.Left="100" Canvas.Top="100" Width="824" Height="824" RadiusX="185" RadiusY="185">
  <Rectangle.Fill><RadialGradientBrush Center="0.5,0.18" GradientOrigin="0.5,0.18" RadiusX="0.75" RadiusY="0.75"><GradientStop Offset="0" Color="#61FFFFFF"/><GradientStop Offset="1" Color="#00FFFFFF"/></RadialGradientBrush></Rectangle.Fill>
 </Rectangle>
 <Rectangle Canvas.Left="101.5" Canvas.Top="101.5" Width="821" Height="821" RadiusX="183.5" RadiusY="183.5" Stroke="#47FFFFFF" StrokeThickness="3"/>
 <Path Data="M492 298C510 470 570 530 742 548C570 566 510 626 492 798C474 626 414 566 242 548C414 530 474 470 492 298Z">
  <Path.Fill><LinearGradientBrush StartPoint="0,0" EndPoint="0,1"><GradientStop Offset="0" Color="#FFFFFF"/><GradientStop Offset="1" Color="#DDEEFF"/></LinearGradientBrush></Path.Fill>
 </Path>
 <Path Fill="#EBFFFFFF" Data="M718 226C725 289 747 311 810 318C747 325 725 347 718 410C711 347 689 325 626 318C689 311 711 289 718 226Z"/>
</Canvas>
'@
function Render([int]$size,[int]$crop){
 # crop>0 trims the grid margin so tiny sizes (taskbar, title bar) use the full square
 $canvas=[Windows.Markup.XamlReader]::Parse($xaml)
 $host_=New-Object Windows.Controls.Grid; $host_.Width=1024-2*$crop; $host_.Height=1024-2*$crop; $host_.ClipToBounds=$true
 $canvas.Margin="-$crop,-$crop,0,0"; [void]$host_.Children.Add($canvas)
 $vb=New-Object Windows.Controls.Viewbox; $vb.Child=$host_; $vb.Width=$size; $vb.Height=$size
 [Windows.Media.RenderOptions]::SetBitmapScalingMode($vb,'HighQuality')
 $vb.Measure([Windows.Size]::new($size,$size)); $vb.Arrange([Windows.Rect]::new(0,0,$size,$size)); $vb.UpdateLayout()
 $bmp=New-Object Windows.Media.Imaging.RenderTargetBitmap $size,$size,96,96,([Windows.Media.PixelFormats]::Pbgra32); $bmp.Render($vb)
 $enc=New-Object Windows.Media.Imaging.PngBitmapEncoder; $enc.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bmp))
 $ms=New-Object IO.MemoryStream; $enc.Save($ms); ,$ms.ToArray()
}
[IO.File]::WriteAllBytes((Join-Path $OutDir 'Still.png'),(Render 1024 0))
# ICO with PNG-compressed entries (supported since Vista)
$sizes=@(256,64,48,32,24,16); $imgs=@(foreach($s in $sizes){,(Render $s $(if($s -le 48){80}else{40}))})
$fs=[IO.File]::Create((Join-Path $OutDir 'Still.ico')); $bw=New-Object IO.BinaryWriter $fs
$bw.Write([uint16]0);$bw.Write([uint16]1);$bw.Write([uint16]$sizes.Count)
$off=6+16*$sizes.Count
for($i=0;$i -lt $sizes.Count;$i++){$s=$sizes[$i];$b=[byte]$(if($s -ge 256){0}else{$s});$bw.Write($b);$bw.Write($b);$bw.Write([byte]0);$bw.Write([byte]0);$bw.Write([uint16]1);$bw.Write([uint16]32);$bw.Write([uint32]$imgs[$i].Length);$bw.Write([uint32]$off);$off+=$imgs[$i].Length}
foreach($d in $imgs){$bw.Write($d)}
$bw.Close()
# self-check: ICO header count and PNG signature of first entry
$ico=[IO.File]::ReadAllBytes((Join-Path $OutDir 'Still.ico'))
if([BitConverter]::ToUInt16($ico,4) -ne $sizes.Count -or $ico[$off-$off+6+16*$sizes.Count] -ne 0x89){throw 'ICO self-check failed'}
"ok png=$((Get-Item (Join-Path $OutDir 'Still.png')).Length) ico=$($ico.Length)"
