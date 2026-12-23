# Rust creates an empty, private staging directory under Program Files.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
function Get-CheckedFile($url, $file, $digest) {
    Invoke-WebRequest -Uri $url -OutFile $file -UseBasicParsing -TimeoutSec 180
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [IO.File]::ReadAllBytes([IO.Path]::Combine($PWD.Path, $file))
        $actual = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '')
    } finally { $sha.Dispose() }
    if ($actual -ne $digest) {
        throw "SHA256: $file"
    }
}
Get-CheckedFile 'https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip' 'python.zip' '4acbed6dd1c744b0376e3b1cf57ce906f9dc9e95e68824584c8099a63025a3c3'
Get-CheckedFile 'https://files.pythonhosted.org/packages/44/3c/d717024885424591d5376220b5e836c2d5293ce2011523c9de23ff7bf068/pip-25.3-py3-none-any.whl' 'pip.zip' '9655943313a94722b7774661c21049070f6bbb0a1516bf02f7c8d5d9201514cd'
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::ExtractToDirectory("$PWD\python.zip", $PWD.Path)
[IO.Compression.ZipFile]::ExtractToDirectory("$PWD\pip.zip", "$PWD\bootstrap")
@('python312.zip','.','Lib\site-packages','bootstrap','import site') | Set-Content python312._pth -Encoding Ascii
$env:PIP_CONFIG_FILE = 'nul'
& .\python.exe -I -m pip --isolated --disable-pip-version-check install --index-url https://pypi.org/simple --target Lib\site-packages --only-binary=:all: --require-hashes --no-deps --no-cache-dir --no-compile -r packages.txt
if ($LASTEXITCODE -ne 0) { throw 'PyPI: installation failed' }
@('python312.zip','.','Lib\site-packages','import site') | Set-Content python312._pth -Encoding Ascii
Remove-Item -LiteralPath python.zip,pip.zip,bootstrap -Recurse -Force
