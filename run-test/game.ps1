Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$form = New-Object System.Windows.Forms.Form
$form.Text = 'Golden Savanna Test Scene'
$form.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::FixedSingle
$form.MaximizeBox = $false
$form.BackColor = [System.Drawing.Color]::FromArgb(34, 84, 42)
$form.StartPosition = 'CenterScreen'
$form.ClientSize = New-Object System.Drawing.Size 720, 320

$panel = New-Object System.Windows.Forms.Panel
$panel.BackColor = [System.Drawing.Color]::FromArgb(245, 238, 213)
$panel.Bounds = New-Object System.Drawing.Rectangle 28, 28, 664, 220
$form.Controls.Add($panel)

$speaker = New-Object System.Windows.Forms.Label
$speaker.Text = 'Elsasani'
$speaker.Font = New-Object System.Drawing.Font('Segoe UI', 19, [System.Drawing.FontStyle]::Bold)
$speaker.ForeColor = [System.Drawing.Color]::FromArgb(122, 78, 36)
$speaker.BackColor = [System.Drawing.Color]::FromArgb(225, 191, 130)
$speaker.TextAlign = 'MiddleCenter'
$speaker.Bounds = New-Object System.Drawing.Rectangle 24, 24, 150, 44
$panel.Controls.Add($speaker)

$line = New-Object System.Windows.Forms.Label
$line.Text = "All packed and ready to rock.`nLet's move!"
$line.Font = New-Object System.Drawing.Font('Segoe UI', 26, [System.Drawing.FontStyle]::Bold)
$line.ForeColor = [System.Drawing.Color]::FromArgb(84, 48, 25)
$line.BackColor = [System.Drawing.Color]::FromArgb(245, 238, 213)
$line.TextAlign = 'MiddleCenter'
$line.Bounds = New-Object System.Drawing.Rectangle 24, 82, 616, 110
$panel.Controls.Add($line)

$caption = New-Object System.Windows.Forms.Label
$caption.Text = 'GOLDEN SAVANNA'
$caption.Font = New-Object System.Drawing.Font('Segoe UI', 16, [System.Drawing.FontStyle]::Bold)
$caption.ForeColor = [System.Drawing.Color]::FromArgb(235, 224, 170)
$caption.BackColor = [System.Drawing.Color]::Transparent
$caption.TextAlign = 'MiddleCenter'
$caption.Bounds = New-Object System.Drawing.Rectangle 28, 260, 664, 36
$form.Controls.Add($caption)

[System.Windows.Forms.Application]::Run($form)
