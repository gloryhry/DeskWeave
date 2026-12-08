param(
    [string]$Executable = (Join-Path $PSScriptRoot '..\dist\DeskWeave-win-x64\DeskWeave.exe'),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\docs\screenshots')
)
# Windows-only. Creates fictional files in an isolated profile, never reads the
# real desktop, and captures only DeskWeave's preview / settings windows.
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$demoRoot = Join-Path ([IO.Path]::GetTempPath()) ('deskweave-demo-' + [Guid]::NewGuid().ToString('N'))
$utf8 = New-Object System.Text.UTF8Encoding $false
$demoProcess = $null
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class DeskWeaveCapture {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left,Top,Right,Bottom; }
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, uint a, out Rect r, int size);
    public static IntPtr Window(uint processId, string title) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h,l) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            if (pid == processId) {
                var s = new StringBuilder(512); GetWindowTextW(h,s,512);
                if (s.ToString() == title) { found=h; return false; }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static Rect Bounds(IntPtr hwnd) {
        Rect r;
        if (DwmGetWindowAttribute(hwnd,9,out r,16) != 0) GetWindowRect(hwnd,out r);
        return r;
    }
}
'@
[void][DeskWeaveCapture]::SetProcessDpiAwarenessContext([IntPtr](-4))
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
$workArea = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$dpiScale = [DeskWeaveCapture]::GetDpiForSystem() / 96.0

$seedSource = @'
import sys, math, json, sqlite3
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter

base, repo = Path(sys.argv[1]), Path(sys.argv[2])
work_w, work_h = float(sys.argv[3]), float(sys.argv[4])
base.mkdir(parents=True)
W, H = 2560, 1600

def wallpaper(dark):
    image = Image.new('RGB', (W,H))
    pixels = image.load()
    top, bottom = ((11,20,45),(44,76,102)) if dark else ((113,164,196),(245,214,179))
    for y in range(H):
        t = y/(H-1)
        color = tuple(round(a+(b-a)*t) for a,b in zip(top,bottom))
        for x in range(W): pixels[x,y] = color
    glow = Image.new('RGBA',(W,H))
    gd = ImageDraw.Draw(glow)
    if dark:
        for i in range(12):
            points=[(x, round(380+110*math.sin(x/560+i/12)+i*17)) for x in range(-80,W+80,24)]
            gd.line(points,fill=(48,200,175,20),width=62)
    else:
        gd.ellipse((1710,155,2100,545),fill=(255,244,214,175))
    image = Image.alpha_composite(image.convert('RGBA'), glow.filter(ImageFilter.GaussianBlur(60)))
    draw=ImageDraw.Draw(image)
    colors = [(38,62,86),(29,49,74),(19,35,59),(13,26,45)] if dark else [(150,175,184),(123,158,172),(89,133,153),(60,105,131)]
    for i,color in enumerate(colors):
        baseline=750+i*190
        points=[(0,H)]
        for x in range(-30,W+30,12):
            y=baseline+100*math.sin(x/420+i*1.9)+56*math.sin(x/180+i*.7)
            points.append((x,round(y)))
        points.append((W,H))
        draw.polygon(points, fill=color+(255,))
    result=base/('wallpaper-dark.png' if dark else 'wallpaper-light.png')
    image.convert('RGB').save(result,optimize=True)
    return result

light, dark = wallpaper(False), wallpaper(True)
desktop, project=base/'demo-desktop',base/'demo-project'
desktop.mkdir(); project.mkdir()
work_files=['季度产品规划.docx','项目进度表.xlsx','设计评审方案.pptx','会议纪要.md','架构说明.pdf','接口规范.txt']
for name in work_files+['快捷笔记.txt','学习清单.md','示例图片.png','演示文档.pdf']:
    p=desktop/name
    if p.suffix=='.png': Image.new('RGB',(120,80),(107,165,192)).save(p)
    elif p.suffix=='.pdf':
        p.write_bytes(b'%PDF-1.4\n% DeskWeave fictional documentation sample\n%%EOF\n')
    else: p.write_text('DeskWeave fictional demo content.\n',encoding='utf-8')
(desktop/'待整理素材').mkdir()
for name in ['设计资源','需求文档']: (project/name).mkdir()
for i,name in enumerate(['原型草图.png','配色参考.png']):
    img=Image.new('RGB',(480,320),[(101,155,184),(105,162,150)][i])
    d=ImageDraw.Draw(img); d.rounded_rectangle((50,50,430,270),radius=24,fill=(232,241,245))
    img.save(project/name)
(project/'发布清单.md').write_text('# Sample release checklist\n',encoding='utf-8')
(project/'数据样本.csv').write_text('item,value\nDemo,42\n',encoding='utf-8')

workspace_w=min(work_w*.68-12, work_w-32-24-250)-32
workspace_h=work_h-64
cw=math.floor((workspace_w-16)/2); rh=math.floor((workspace_h-16)/2)
for mode,wall in [('light',light),('dark',dark)]:
    profile=base/f'profile-{mode}'; profile.mkdir()
    config=f'''theme_mode = "{mode}"
panel_opacity = 0.78
left_ratio = 0.68
auto_start = false
show_lunar = true
show_solar_terms = true
show_festivals = true
memo_width = 420.0
memo_height = 540.0
[wallpaper]
source = "local"
local_image = {json.dumps(str(wall), ensure_ascii=False)}
scale_mode = "fill"
blur = 0.0
dim = 0.0
auto_update = false
[schedule]
mode = "big_small_week"
rest_weekday = 7
alt_weekday = 6
anchor_date = "2026-12-07"
anchor_is_off = true
'''
    (profile/'config.toml').write_text(config,encoding='utf-8')
    db=sqlite3.connect(profile/'deskweave.db')
    db.executescript((repo/'db/schema.sql').read_text(encoding='utf-8'))
    db.execute('PRAGMA user_version = 3')
    db.executemany('INSERT INTO app_state(key,value) VALUES(?,?)', [('layout_v2_initialized','1'),('palette_v2_migrated','1')])
    for pid,title,kind,target,x,y,w,h in [
        (1,'桌面','virtual',None,0,rh+16,cw,workspace_h-rh-16),
        (2,'工作文档','virtual',None,0,0,cw,rh),
        (3,'项目资料','folder',str(project),cw+16,0,workspace_w-cw-16,workspace_h)]:
        db.execute('INSERT INTO partitions(id,title,kind,target_path,x,y,width,height,sort_order) VALUES(?,?,?,?,?,?,?,?,?)',
            (pid,title,kind,target,x,y,w,h,pid))
    for order,name in enumerate(work_files):
        db.execute('INSERT INTO partition_items(partition_id,file_path,display_name,sort_order) VALUES(2,?,?,?)',(str(desktop/name),name,order))
    for year in [2026,2027]:
        db.execute('INSERT INTO holiday_sources(year,status,last_success,last_checked,source_url) VALUES(?,?,?,?,?)',
            (year,'synced','2026-12-08T09:00:00+08:00','2026-12-08T09:00:00+08:00','https://www.gov.cn/'))
    for day in range(1,8): db.execute('INSERT INTO holidays VALUES(?,?,?,?)',(2026,f'2026-10-{day:02}','国庆节',1))
    for day in range(1,4): db.execute('INSERT INTO holidays VALUES(?,?,?,?)',(2027,f'2027-01-{day:02}','元旦（演示）',1))
    db.execute('INSERT INTO holidays VALUES(?,?,?,?)',(2027,'2027-01-04','补班（演示）',0))
    db.executemany('INSERT INTO calendar_colors(date,color_hex) VALUES(?,?)',[(f'2026-12-{d:02}',c) for d,c in [(8,'#0A7CDF'),(12,'#FC4A46'),(18,'#FF890E'),(25,'#4DBF68')]])
    db.executemany('INSERT INTO calendar_memos(date,content,is_done,sort_order) VALUES(?,?,?,?)',[
        ('2026-12-08','完成界面图标与主题适配',1,0),
        ('2026-12-08','整理新版本发布说明与功能清单',0,1),
        ('2026-12-08','复核日历排班与倒计时排序逻辑',0,2),
        ('2026-12-05','完成桌面分区自动避让测试',1,0),
        ('2026-12-15','同步下月排班计划',0,0)])
    db.executemany('INSERT INTO calendar_notes(date,content) VALUES(?,?)',[
        ('2026-12-08','下午三点同步设计稿细节，确认浅色与深色模式下的磨砂对比度。'),
        ('2026-12-11','整理季度资料归档目录。')])
    db.executemany('INSERT INTO countdown_events(title,target_date,sort_order) VALUES(?,?,?)',[
        ('年度项目复盘会','2026-12-18',0),('Q4 版本正式发布','2026-12-25',1),('2027 年元旦','2027-01-01',2)])
    db.executemany('INSERT INTO batch_todo_rules(content,kind_json,start_date,end_date) VALUES(?,?,?,?)',[
        ('每周项目例会同步',json.dumps({'Weekly':[1]}),'2026-12-01','2026-12-31'),
        ('月度数据备份与归档',json.dumps({'Monthly':[28]}),'2026-12-01','2027-06-30')])
    db.commit(); db.close()
print('Fictional desktop, local wallpaper and two demo profiles prepared.')
'@

$verifySource = @'
import sys, hashlib
from pathlib import Path
from PIL import Image, ImageStat
out=Path(sys.argv[1]); hashes=set()
for p in sorted(out.glob('0[1-6]-*.png')):
    image=Image.open(p).convert('RGB')
    if p.name[:2] in ('01','02','03','04'):
        height=round(image.height*1600/image.width)
        image=image.resize((1600,height),Image.Resampling.LANCZOS)
    else:
        # Remove the thin DWM frame and its rounded corner background pixels.
        image=image.crop((4,4,image.width-4,image.height-4))
    image.save(p,optimize=True)
    thumb=image.resize((100,100)).convert('L')
    coverage=sum(v>15 for v in thumb.tobytes())/10000
    assert p.stat().st_size>30000, f'{p.name}: unexpectedly small image'
    assert coverage>.5, f'{p.name}: blank/black screen'
    assert image.width>=700 and image.height>=400, f'{p.name}: invalid bounds'
    digest=hashlib.sha256(p.read_bytes()).hexdigest()
    assert digest not in hashes, f'{p.name}: duplicated scene'
    hashes.add(digest)
    print(f'{p.name}: {image.width}x{image.height}, {p.stat().st_size:,} bytes, visible {coverage:.0%}')
assert len(hashes)==6, 'Expected six distinct screenshots'
'@

try {
    $seedPath = Join-Path $demoRoot 'seed.py'
    New-Item -ItemType Directory -Force -Path $demoRoot | Out-Null
    # seed.py creates its own root; keep preparation and generated data separate.
    $dataRoot = Join-Path $demoRoot 'data'
    [IO.File]::WriteAllText($seedPath, $seedSource, $utf8)
    & python $seedPath $dataRoot $projectRoot ($workArea.Width / $dpiScale) ($workArea.Height / $dpiScale)
    if ($LASTEXITCODE -ne 0) { throw 'Demo data preparation failed' }
    $scenes = @(
        @('desktop','light','01-desktop-light.png'),
        @('memo','light','02-memo-countdown.png'),
        @('year','light','03-calendar-year.png'),
        @('dark','dark','04-desktop-dark.png'),
        @('settings-partitions','light','05-settings-partitions.png'),
        @('settings-calendar','light','06-settings-calendar.png')
    )
    foreach ($scene in $scenes) {
        $profile = Join-Path $dataRoot ('profile-' + $scene[1])
        $demoDesktop = Join-Path $dataRoot 'demo-desktop'
        $demoProject = Join-Path $dataRoot 'demo-project'
        $arguments = @('--preview','--no-autostart','--offline',
            '--profile',"`"$profile`"",'--demo-desktop',"`"$demoDesktop`"",
            '--demo-path-alias',"`"$demoProject=C:\Users\Demo\Documents\Projects`"",
            '--demo-path-alias',"`"$profile=C:\Users\Demo\AppData\Local\DeskWeave`"",
            '--demo-scene',$scene[0],'--demo-date','2026-12-08','--demo-duration-ms','5500')
        $demoProcess = Start-Process -FilePath $Executable -ArgumentList $arguments -PassThru
        Start-Sleep -Milliseconds 2800
        if ($demoProcess.HasExited) { throw "Preview exited before capture: $($scene[0])" }
        $area = $workArea
        if ($scene[0].StartsWith('settings-')) {
            $hwnd = [DeskWeaveCapture]::Window([uint32]$demoProcess.Id, 'DeskWeave · 设置中心')
            if ($hwnd -eq [IntPtr]::Zero) { throw 'Settings window missing; capture cancelled' }
            $bounds = [DeskWeaveCapture]::Bounds($hwnd)
            $area = New-Object System.Drawing.Rectangle $bounds.Left, $bounds.Top, ($bounds.Right-$bounds.Left), ($bounds.Bottom-$bounds.Top)
        }
        $bitmap = New-Object System.Drawing.Bitmap $area.Width, $area.Height
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
            $bitmap.Save((Join-Path $OutputDirectory $scene[2]), [System.Drawing.Imaging.ImageFormat]::Png)
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
        if (-not $demoProcess.WaitForExit(8000)) { throw 'Demo preview did not exit on schedule' }
        if ($demoProcess.ExitCode -ne 0) { throw "Demo preview failed: $($demoProcess.ExitCode)" }
        Write-Output "Captured $($scene[2])"
        $demoProcess.Dispose()
        $demoProcess = $null
    }
    $verifyPath = Join-Path $demoRoot 'verify.py'
    [IO.File]::WriteAllText($verifyPath, $verifySource, $utf8)
    & python $verifyPath $OutputDirectory
    if ($LASTEXITCODE -ne 0) { throw 'Screenshot checks failed; inspect before publishing' }
} finally {
    if ($null -ne $demoProcess) {
        if (-not $demoProcess.HasExited) {
            $controller = [DeskWeaveCapture]::Window([uint32]$demoProcess.Id, 'DeskWeave preview controller')
            if ($controller -ne [IntPtr]::Zero) {
                [void][DeskWeaveCapture]::PostMessageW($controller, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
            }
            if (-not $demoProcess.WaitForExit(3000)) { $demoProcess.Kill() }
        }
        $demoProcess.Dispose()
    }
    if (Test-Path -LiteralPath $demoRoot) { Remove-Item -LiteralPath $demoRoot -Recurse -Force }
}
