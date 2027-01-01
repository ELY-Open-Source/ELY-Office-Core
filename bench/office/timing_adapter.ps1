# Drives one Office application for eoc-bench. -Pipe holds the session, -Relay is the program the driver starts per round.
# Run it only through timing_run.py under the Office lock.
param([Parameter(Mandatory)][string]$Library, [ValidateSet('word', 'excel', 'powerpoint')][string]$App,
    [ValidateSet('default', 'still')][string]$Screen = 'default', [switch]$Cold, [string]$Pipe, [string]$Relay, [switch]$Compile, [int]$Calls)
$ErrorActionPreference = 'Stop'
if ($Compile) {
    $source = Get-ChildItem -LiteralPath $PSScriptRoot -Filter 'timing_*.cs' | Sort-Object Name | ForEach-Object FullName
    Add-Type -Path $source -OutputAssembly $Library -OutputType Library -CompilerOptions '/optimize+', '/nullable:disable'
    exit 0
}
Add-Type -LiteralPath $Library
if ($Relay) { exit [Eoc.Timing.Server]::Relay($Relay) }
if ($Calls) { exit [Eoc.Timing.Server]::Overhead($App, $Calls) }
exit [Eoc.Timing.Server]::Host($App, $Screen -eq 'default', $Cold, $Pipe)
