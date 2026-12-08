param(
    [string]$Tag = '',
    [string]$OutputPath = 'dist\RELEASE_NOTES.md',
    [string]$ChecksumsPath = 'dist\SHA256SUMS.txt',
    [string]$Repository = '',
    [string]$ChangelogPath = 'CHANGELOG.md',
    [switch]$StrictTag
)

$ErrorActionPreference = 'Stop'

function Invoke-Git {
    param([string[]]$Arguments, [switch]$Optional)
    $previousErrorPreference = $ErrorActionPreference
    try {
        # Missing optional refs are expected; do not let native stderr terminate PS 5.1.
        $ErrorActionPreference = 'Continue'
        $lines = @(& git -c i18n.logOutputEncoding=utf-8 @Arguments 2>$null)
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorPreference
    }
    if ($exitCode -ne 0 -and -not $Optional) {
        throw "git $($Arguments -join ' ') failed (exit $exitCode)."
    }
    [pscustomobject]@{
        Success = ($exitCode -eq 0)
        Output = ($lines -join "`n").TrimEnd([char[]]"`r`n")
    }
}

function Get-CommitCategory {
    param([string]$Subject)
    if ($Subject -match '^(?<type>feat|fix|bugfix|hotfix|perf|refactor|docs|doc|ci|build|chore|test|style|revert)(\([^)]+\))?!?:\s*') {
        switch ($Matches.type.ToLowerInvariant()) {
            'feat' { return '✨ 新增功能' }
            { $_ -in @('fix', 'bugfix', 'hotfix', 'revert') } { return '🐛 问题修复' }
            { $_ -in @('perf', 'refactor', 'style') } { return '⚡ 优化与重构' }
            default { return '📝 文档与工程' }
        }
    }
    if ($Subject -match 'feat|\badd\b|新增|支持|实现|引入|功能') { return '✨ 新增功能' }
    if ($Subject -match 'fix|bug|修复|修正|解决|崩溃|闪退|错位|重叠|异常|回归') { return '🐛 问题修复' }
    if ($Subject -match 'perf|refactor|\bopt\b|优化|重构|性能|改进|调整|提升') { return '⚡ 优化与重构' }
    if ($Subject -match 'doc|readme|\bci\b|workflow|build|test|chore|release|文档|测试|构建|发布|脚本|流程') { return '📝 文档与工程' }
    return '📌 其他变更'
}

function Get-CommitSuffix {
    param([string]$FullHash, [string]$ShortHash, [string]$Repo)
    if ($Repo) { return ('([{0}](https://github.com/{1}/commit/{2}))' -f $ShortHash, $Repo, $FullHash) }
    return ('(`{0}`)' -f $ShortHash)
}

$previousOutputEncoding = [Console]::OutputEncoding
$locationPushed = $false
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { throw 'Git is required to generate release notes.' }
    $repositoryRoot = (Invoke-Git -Arguments @('rev-parse', '--show-toplevel')).Output
    Push-Location -LiteralPath $repositoryRoot
    $locationPushed = $true

    if (-not $Repository) { $Repository = $env:GITHUB_REPOSITORY }
    if (-not $Repository) {
        $remote = Invoke-Git -Arguments @('remote', 'get-url', 'origin') -Optional
        if ($remote.Success -and $remote.Output -match 'github\.com[:/]([^/\s]+/[^/\s]+?)(?:\.git)?$') {
            $Repository = $Matches[1]
        }
    }
    if ($Repository -and $Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') {
        throw 'Repository must use the GitHub owner/repository format.'
    }

    $tagExists = $false
    $preview = $false
    $targetRef = 'HEAD'
    if ($Tag) {
        $tagProbe = Invoke-Git -Arguments @('rev-parse', '--verify', '--quiet', "refs/tags/${Tag}^{commit}") -Optional
        if ($tagProbe.Success) {
            $targetRef = "refs/tags/$Tag"
            $targetCommit = $tagProbe.Output
            $tagExists = $true
        } else {
            if ($StrictTag) { throw "Release tag '$Tag' does not exist locally." }
            Write-Host "[preview] Tag '$Tag' not found locally; using HEAD for dry-run preview."
            $targetCommit = (Invoke-Git -Arguments @('rev-parse', '--verify', 'HEAD')).Output
            $preview = $true
        }
    } else {
        $exactTag = Invoke-Git -Arguments @('describe', '--tags', '--exact-match', 'HEAD') -Optional
        if ($exactTag.Success) {
            $Tag = $exactTag.Output
            $targetRef = "refs/tags/$Tag"
            $targetCommit = (Invoke-Git -Arguments @('rev-parse', '--verify', "refs/tags/${Tag}^{commit}")).Output
            $tagExists = $true
        } else {
            if ($StrictTag) { throw 'HEAD has no exact tag; provide an existing release tag.' }
            $Tag = 'HEAD'
            $targetCommit = (Invoke-Git -Arguments @('rev-parse', '--verify', 'HEAD')).Output
        }
    }

    $previousTag = ''
    $parent = Invoke-Git -Arguments @('rev-parse', '--verify', '--quiet', "${targetRef}^") -Optional
    if ($parent.Success) {
        $previousProbe = Invoke-Git -Arguments @('describe', '--tags', '--abbrev=0', '--match', 'v*', "${targetRef}^") -Optional
        if (-not $previousProbe.Success) {
            $previousProbe = Invoke-Git -Arguments @('describe', '--tags', '--abbrev=0', "${targetRef}^") -Optional
        }
        if ($previousProbe.Success -and $previousProbe.Output -ne $Tag) {
            $verifiedPrevious = Invoke-Git -Arguments @('rev-parse', '--verify', '--quiet', "refs/tags/$($previousProbe.Output)^{commit}") -Optional
            if ($verifiedPrevious.Success) { $previousTag = $previousProbe.Output }
        }
    }
    $commitRange = if ($previousTag) { "refs/tags/$previousTag..$targetRef" } else { $targetRef }
    $displayRange = if ($previousTag) { "$previousTag..$Tag" } else { "$Tag (全部历史)" }

    $markdown = [System.Collections.Generic.List[string]]::new()
    $markdown.Add("# DeskWeave $Tag")
    $markdown.Add('')
    if ($preview) {
        $markdown.Add(('本地预览：标签 `{0}` 尚未创建，以下内容基于当前 HEAD（`{1}`）的提交记录；未提交的工作区改动不在记录内。' -f $Tag, $targetCommit.Substring(0, 7)))
        $markdown.Add('')
    }
    $markdown.Add(('提交范围：`{0}`。' -f $displayRange))
    $markdown.Add('')

    $changelogSection = ''
    if (Test-Path -LiteralPath $ChangelogPath -PathType Leaf) {
        $changelogLines = [System.IO.File]::ReadAllLines((Resolve-Path -LiteralPath $ChangelogPath).Path, [System.Text.Encoding]::UTF8)
        $version = $Tag -replace '^v', ''
        $escapedVersion = [regex]::Escape($version)
        # Exact version boundary prevents v0.2.0 from matching v0.2.0-beta.1.
        $headingPattern = '^##\s+(?:\[v?' + $escapedVersion + '\]|v?' + $escapedVersion + ')(?:\s|$)'
        $sectionLines = [System.Collections.Generic.List[string]]::new()
        $collecting = $false
        foreach ($line in $changelogLines) {
            if ($collecting -and $line -match '^##\s+') { break }
            if ($collecting) { $sectionLines.Add($line) }
            elseif ($line -match $headingPattern) { $collecting = $true }
        }
        $changelogSection = ($sectionLines -join "`n").Trim()
    }

    if ($changelogSection) {
        $markdown.Add($changelogSection)
        $markdown.Add('')
    } else {
        $categories = [ordered]@{
            '✨ 新增功能' = [System.Collections.Generic.List[string]]::new()
            '🐛 问题修复' = [System.Collections.Generic.List[string]]::new()
            '⚡ 优化与重构' = [System.Collections.Generic.List[string]]::new()
            '📝 文档与工程' = [System.Collections.Generic.List[string]]::new()
            '📌 其他变更' = [System.Collections.Generic.List[string]]::new()
        }
        $format = '__COMMIT_START__%n%H%n%h%n%s%n__BODY_START__%n%b%n__COMMIT_END__'
        $log = (Invoke-Git -Arguments @('log', '--no-merges', "--format=$format", $commitRange, '--')).Output
        $commitPattern = '(?ms)^__COMMIT_START__\r?\n(?<full>[0-9a-f]+)\r?\n(?<short>[0-9a-f]+)\r?\n(?<subject>[^\r\n]*)\r?\n__BODY_START__\r?\n(?<body>.*?)^__COMMIT_END__\r?$'
        $commits = [regex]::Matches($log, $commitPattern)
        foreach ($commit in $commits) {
            $subject = $commit.Groups['subject'].Value
            $category = Get-CommitCategory -Subject $subject
            $displaySubject = $subject -replace '^(feat|fix|bugfix|hotfix|perf|refactor|docs|doc|ci|build|chore|test|style|revert)(\([^)]+\))?!?:\s*', ''
            $suffix = Get-CommitSuffix -FullHash $commit.Groups['full'].Value -ShortHash $commit.Groups['short'].Value -Repo $Repository
            $categories[$category].Add("- $displaySubject $suffix")
            $highlights = [System.Collections.Generic.List[string]]::new()
            $fixHighlights = [System.Collections.Generic.List[string]]::new()
            foreach ($line in ($commit.Groups['body'].Value -split '\r?\n')) {
                $highlight = ''
                $fixCandidate = $false
                if ($line -match '^[一二三四五六七八九十]+、\s*(.+)') {
                    $highlight = $Matches[1].Trim()
                } elseif ($line -match '^\d+[.、)]\s*(.+)') {
                    $highlight = $Matches[1].Trim()
                    $fixCandidate = $true
                } elseif ($line -match '^[-*•]\s*(.+)') {
                    $highlight = $Matches[1].Trim()
                    $fixCandidate = $true
                }
                if (-not $highlight) { continue }
                if ($fixCandidate -and $category -ne '🐛 问题修复' -and $highlight -match '修复|^(修正|解决|fix\b|bugfix\b)') {
                    if (-not $fixHighlights.Contains($highlight)) { $fixHighlights.Add($highlight) }
                } elseif (-not $highlights.Contains($highlight)) {
                    $highlights.Add($highlight)
                }
            }
            foreach ($highlight in ($highlights | Select-Object -First 8)) { $categories[$category].Add("  - $highlight") }
            foreach ($fixHighlight in $fixHighlights) { $categories['🐛 问题修复'].Add("- $fixHighlight $suffix") }
        }
        foreach ($category in $categories.Keys) {
            if ($categories[$category].Count -eq 0) { continue }
            $markdown.Add("## $category")
            $markdown.Add('')
            foreach ($line in $categories[$category]) { $markdown.Add($line) }
            $markdown.Add('')
        }
        if ($commits.Count -eq 0) {
            $markdown.Add('此范围内没有可列出的非合并提交。')
            $markdown.Add('')
        }
    }

    $markdown.Add('## 📦 下载说明')
    $markdown.Add('')
    $markdown.Add('- `DeskWeave-win-x64.zip`（推荐）：完整便携包，包含主程序、README、许可证、第三方声明、文档与示例截图。')
    $markdown.Add('- `DeskWeave.exe`：单文件主程序（Windows 10/11 x64，静态链接运行库）。')
    $markdown.Add('- `DeskWeave-source.zip`：完整源码、锁文件、构建脚本与工作流归档。')
    $markdown.Add('- `SHA256SUMS.txt`：发布产物 SHA-256 校验清单。')
    $markdown.Add('')
    if (Test-Path -LiteralPath $ChecksumsPath -PathType Leaf) {
        $checksums = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $ChecksumsPath).Path, [System.Text.Encoding]::UTF8).Trim()
        if ($checksums) {
            $markdown.Add('## 🔐 文件校验（SHA-256）')
            $markdown.Add('')
            $markdown.Add('```text')
            $markdown.Add($checksums)
            $markdown.Add('```')
            $markdown.Add('')
        }
    }
    if ($Repository) {
        $linkTarget = if ($tagExists) { $Tag } else { $targetCommit }
        $escapedTarget = [uri]::EscapeDataString($linkTarget)
        $markdown.Add('## 🔗 变更对比')
        $markdown.Add('')
        if ($previousTag) {
            $escapedPrevious = [uri]::EscapeDataString($previousTag)
            $markdown.Add(('[查看 {0} → {1} 的全部变更](https://github.com/{2}/compare/{3}...{4})' -f $previousTag, $Tag, $Repository, $escapedPrevious, $escapedTarget))
        } else {
            $markdown.Add(('[查看此版本的完整提交历史](https://github.com/{0}/commits/{1})' -f $Repository, $escapedTarget))
        }
        $markdown.Add('')
    }

    $absoluteOutput = [System.IO.Path]::GetFullPath($OutputPath)
    $outputDirectory = Split-Path -Parent $absoluteOutput
    if (-not (Test-Path -LiteralPath $outputDirectory)) { New-Item -ItemType Directory -Path $outputDirectory -Force | Out-Null }
    [System.IO.File]::WriteAllText($absoluteOutput, ($markdown -join "`n"), [System.Text.UTF8Encoding]::new($false))
    Write-Host "Release notes written to $absoluteOutput"
    Write-Host "Commit range: $commitRange"
} finally {
    if ($locationPushed) { Pop-Location }
    [Console]::OutputEncoding = $previousOutputEncoding
}
