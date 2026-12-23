# Prints the process id and title of the window in front.
Add-Type 'using System; using System.Text; using System.Runtime.InteropServices; public static class F {
 [DllImport("user32")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
 [DllImport("user32", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n); }'
$end = (Get-Date).AddSeconds([int]$args[0]); $last = ''
while ((Get-Date) -lt $end) { $h = [F]::GetForegroundWindow(); $p = 0; [void][F]::GetWindowThreadProcessId($h, [ref]$p)
  $n = (Get-Process -Id $p -ErrorAction SilentlyContinue).Path; if ("$p" -ne $last) { $last = "$p"; $t = ''
  if ($n -like '*ms-playwright*' -or $n -like '*tidepull-lab*') { $s = New-Object Text.StringBuilder 200; [void][F]::GetWindowText($h, $s, 200); $t = $s.ToString() } else { $n = 'another program' }
  "$(Get-Date -Format HH:mm:ss.fff) $p $n | $t" }; Start-Sleep -Milliseconds 100 }
