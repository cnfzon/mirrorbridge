#Requires -Version 5.1
<#
.SYNOPSIS
    Read-only capability probe for a Windows 11 PC that will run MirrorBridge.

.DESCRIPTION
    Prints one JSON document. It does not pair, advertise, install anything, or
    change a setting. It omits the computer name, user name, Bluetooth address and
    device identifiers.

    Run it in Windows PowerShell 5.1 (powershell.exe). PowerShell 7 cannot load
    WinRT types directly.

.PARAMETER ProbeGatt
    Also asks Windows to create, but never advertise, local GATT services. This
    shows whether Windows blocks the services that BLE HID needs.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\probe-windows.ps1 -ProbeGatt
#>
[CmdletBinding()]
param([switch]$ProbeGatt)

$ErrorActionPreference = 'Stop'

if ($PSVersionTable.PSEdition -eq 'Core') {
    throw 'Run this script with Windows PowerShell 5.1 (powershell.exe).'
}

Add-Type -AssemblyName System.Runtime.WindowsRuntime
$script:AsTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
    Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    } | Select-Object -First 1

function Wait-WinRt($Operation, [Type]$ResultType) {
    $task = $script:AsTask.MakeGenericMethod($ResultType).Invoke($null, @($Operation))
    if (-not $task.Wait(10000)) { throw 'WinRT operation timed out after 10 s.' }
    $task.Result
}

# A failed probe is reported as an error, never as "unsupported".
function Invoke-Probe([scriptblock]$Body) {
    try { & $Body }
    catch { [ordered]@{ error = $_.Exception.GetBaseException().Message } }
}

$os = Invoke-Probe {
    $v = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    [ordered]@{
        build        = "$($v.CurrentBuildNumber).$($v.UBR)"
        release      = $v.DisplayVersion
        architecture = $env:PROCESSOR_ARCHITECTURE
    }
}

$gpu = Invoke-Probe {
    , @(Get-CimInstance Win32_VideoController | ForEach-Object {
        [ordered]@{ name = $_.Name; driver = $_.DriverVersion }
    })
}

$hevc = Invoke-Probe {
    $packages = @(Get-AppxPackage -Name 'Microsoft.HEVCVideoExtension*')
    [ordered]@{
        storeExtension = @($packages | ForEach-Object { "$($_.Name) $($_.Version)" })
        note           = 'Package presence only. Decoding must be tested separately.'
    }
}

$bluetooth = Invoke-Probe {
    $type = [Windows.Devices.Bluetooth.BluetoothAdapter, Windows.Devices.Bluetooth, ContentType = WindowsRuntime]
    $adapter = Wait-WinRt ($type::GetDefaultAsync()) $type
    if ($null -eq $adapter) {
        [ordered]@{ adapterPresent = $false }
    }
    else {
        $radioType = [Windows.Devices.Radios.Radio, Windows.Devices.Radios, ContentType = WindowsRuntime]
        $radio = Wait-WinRt ($adapter.GetRadioAsync()) $radioType
        [ordered]@{
            adapterPresent          = $true
            radioState              = if ($radio) { "$($radio.State)" } else { 'Unknown' }
            lowEnergySupported      = $adapter.IsLowEnergySupported
            peripheralRoleSupported = $adapter.IsPeripheralRoleSupported
            secureConnections       = $adapter.AreLowEnergySecureConnectionsSupported
        }
    }
}

$gatt = 'not requested'
if ($ProbeGatt) {
    $gatt = Invoke-Probe {
        $type = [Windows.Devices.Bluetooth.GenericAttributeProfile.GattServiceProvider, Windows.Devices.Bluetooth, ContentType = WindowsRuntime]
        $resultType = [Windows.Devices.Bluetooth.GenericAttributeProfile.GattServiceProviderResult, Windows.Devices.Bluetooth, ContentType = WindowsRuntime]
        $services = [ordered]@{
            # Unassigned UUID: the control case. If it fails, the others prove nothing.
            control           = [guid]'6f1c0a52-52a4-4a5e-9a5c-3f0f3c1f7b10'
            humanInterface    = [guid]'00001812-0000-1000-8000-00805f9b34fb'
            battery           = [guid]'0000180f-0000-1000-8000-00805f9b34fb'
            deviceInformation = [guid]'0000180a-0000-1000-8000-00805f9b34fb'
        }
        $results = [ordered]@{}
        foreach ($name in $services.Keys) {
            $uuid = $services[$name]
            $results[$name] = Invoke-Probe {
                "$((Wait-WinRt ($type::CreateAsync($uuid)) $resultType).Error)"
            }
        }
        $results
    }
}

$apple = Invoke-Probe {
    $service = Get-Service -Name 'Apple Mobile Device Service' -ErrorAction SilentlyContinue
    [ordered]@{ mobileDeviceService = if ($service) { "$($service.Status)" } else { 'NotInstalled' } }
}

[ordered]@{
    schemaVersion = 1
    os            = $os
    gpu           = $gpu
    hevc          = $hevc
    bluetooth     = $bluetooth
    gattCreate    = $gatt
    appleSupport  = $apple
} | ConvertTo-Json -Depth 5
