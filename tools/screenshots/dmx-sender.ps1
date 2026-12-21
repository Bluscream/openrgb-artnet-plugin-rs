<#
.SYNOPSIS
    Sends test DMX to this PC for the screenshot instance: a moving rainbow on Art-Net
    universe 0 and fixed colours on sACN universe 1, 30 times a second, for -Seconds.

.DESCRIPTION
    Unicast to 127.0.0.1 only (no broadcast, no multicast), so nothing else on the network
    receives it. Started by tools/screenshots.ps1; also usable by hand against a running
    OpenRGB with the plugin: pwsh tools/screenshots/dmx-sender.ps1 -Seconds 10
#>
[CmdletBinding()]
param(
    [int] $Seconds = 120,
    # DMX_SENDER_ARTNET_PORT: set by tools/screenshots.ps1 for its test instance.
    [int] $ArtnetPort = $(if ($env:DMX_SENDER_ARTNET_PORT) { [int]$env:DMX_SENDER_ARTNET_PORT } else { 6454 }),
    [int] $SacnPort = 5568
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function New-ArtDmx([int] $Universe, [byte[]] $Data) {
    $p = [Collections.Generic.List[byte]]::new()
    $p.AddRange([Text.Encoding]::ASCII.GetBytes("Art-Net`0"))
    $p.AddRange([byte[]](0x00, 0x50, 0, 14, 0, 0))          # OpDmx (LE), version 14, seq, physical
    $p.AddRange([byte[]](($Universe -band 0xFF), ($Universe -shr 8)))
    $p.AddRange([byte[]](($Data.Length -shr 8), ($Data.Length -band 0xFF)))
    $p.AddRange($Data)
    return , $p.ToArray()
}

# ANSI E1.31-2018 data packet: root layer, framing layer, DMP layer.
$cid = [Guid]::Parse('6f0a5c1e-3b1d-4e57-9a52-8d0c1f2e7a41').ToByteArray()

# Big-endian 16 bits; the unary comma keeps the array from being unrolled into Object[].
function U16([int] $v) {
    return , [byte[]]@((($v -shr 8) -band 0xFF), ($v -band 0xFF))
}

function New-SacnPacket([int] $Universe, [int] $Sequence, [byte[]] $Data) {
    $count = $Data.Length + 1                                 # plus the start code
    $dmpLen = 10 + $count
    $framingLen = 77 + $dmpLen
    $rootLen = 22 + $framingLen
    $p = [Collections.Generic.List[byte]]::new()
    $p.AddRange((U16 0x0010)); $p.AddRange((U16 0))     # preamble, postamble
    $p.AddRange([Text.Encoding]::ASCII.GetBytes("ASC-E1.17`0`0`0"))
    $p.AddRange((U16 (0x7000 -bor $rootLen))); $p.AddRange([byte[]](0, 0, 0, 4)); $p.AddRange($cid)
    $p.AddRange((U16 (0x7000 -bor $framingLen))); $p.AddRange([byte[]](0, 0, 0, 2))
    $name = [byte[]]::new(64); [Text.Encoding]::ASCII.GetBytes('dmx-sender').CopyTo($name, 0); $p.AddRange($name)
    $p.Add(100)                                               # priority
    $p.AddRange((U16 0))                                   # sync address
    $p.Add([byte]($Sequence -band 0xFF)); $p.Add(0)           # sequence, options
    $p.AddRange((U16 $Universe))
    $p.AddRange((U16 (0x7000 -bor $dmpLen))); $p.Add(0x02); $p.Add(0xA1)
    $p.AddRange((U16 0)); $p.AddRange((U16 1)); $p.AddRange((U16 $count))
    $p.Add(0)                                                 # null start code
    $p.AddRange($Data)
    return , $p.ToArray()
}

function Get-Hue([double] $h) {
    $h = ($h % 1 + 1) % 1 * 6
    $x = [byte](255 * (1 - [Math]::Abs($h % 2 - 1)))
    switch ([int][Math]::Floor($h)) {
        0 { return 255, $x, 0 } 1 { return $x, 255, 0 } 2 { return 0, 255, $x }
        3 { return 0, $x, 255 } 4 { return $x, 0, 255 } default { return 255, 0, $x }
    }
}

$udp = [Net.Sockets.UdpClient]::new()
$stop = [DateTime]::UtcNow.AddSeconds($Seconds)
$seq = 0
try {
    while ([DateTime]::UtcNow -lt $stop) {
        $t = [Environment]::TickCount64 / 4000.0
        # Universe 0: 16 strip LEDs (channels 1-48), then 11 keypad keys (49-81).
        $art = [byte[]]::new(82)
        for ($i = 0; $i -lt 27; $i++) {
            $rgb = Get-Hue ($t + $i / 16.0)
            $art[$i * 3] = $rgb[0]; $art[$i * 3 + 1] = $rgb[1]; $art[$i * 3 + 2] = $rgb[2]
        }
        $packet = New-ArtDmx 0 $art
        [void]$udp.Send($packet, $packet.Length, '127.0.0.1', $ArtnetPort)

        # sACN universe 1: 12 ring LEDs in GRB order (orange), logo on channels 37-39 (blue).
        $sacn = [byte[]]::new(39)
        for ($i = 0; $i -lt 12; $i++) { $sacn[$i * 3] = 90; $sacn[$i * 3 + 1] = 255; $sacn[$i * 3 + 2] = 0 }
        $sacn[36] = 0; $sacn[37] = 80; $sacn[38] = 255
        $packet = New-SacnPacket 1 $seq $sacn
        [void]$udp.Send($packet, $packet.Length, '127.0.0.1', $SacnPort)
        $seq++
        Start-Sleep -Milliseconds 33
    }
}
finally {
    $udp.Dispose()
}
