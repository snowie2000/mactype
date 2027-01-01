Set-StrictMode -Version Latest

$script:Utf8WithoutBom = [System.Text.UTF8Encoding]::new($false)

function Write-CharacterizationJson {
    param(
        [Parameter(Mandatory)] [string] $Path,
        [Parameter(Mandatory)] $Value,
        [ValidateRange(1, 100)] [int] $Depth = 12
    )

    [System.IO.File]::WriteAllText(
        $Path,
        ($Value | ConvertTo-Json -Depth $Depth),
        $script:Utf8WithoutBom
    )
}

function Write-CharacterizationText {
    param(
        [Parameter(Mandatory)] [string] $Path,
        [AllowEmptyString()] [string] $Value
    )

    [System.IO.File]::WriteAllText($Path, $Value, $script:Utf8WithoutBom)
}

Export-ModuleMember -Function Write-CharacterizationJson, Write-CharacterizationText
