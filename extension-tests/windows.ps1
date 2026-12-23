# Lists the visible windows of one program on the current desktop; -Png saves a picture of the last.
param([int]$ProcessId, [string]$Png)
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Drawing;
public static class W {
  delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  struct R { public int l, t, r, b; }
  public static List<string> List(uint pid, string png) {
    var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) { var s = new StringBuilder(300); GetWindowText(h, s, 300);
        o.Add((h == GetForegroundWindow() ? "front: " : "") + s);
        if (!string.IsNullOrEmpty(png)) { R r; GetWindowRect(h, out r);
          if (r.r > r.l) using (var b = new Bitmap(r.r - r.l, r.b - r.t)) using (var g = Graphics.FromImage(b)) {
            var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); b.Save(png.Replace(".png", "-" + o.Count + ".png")); } } }
      return true; }, IntPtr.Zero);
    return o; } }
'@
[W]::List($ProcessId, $Png)
