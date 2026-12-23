# Drives the app's "Download a video" window on the current desktop: waits for the qualities, moves the
# choice (-Keys: virtual key codes), saves into -Dir, takes a picture, presses Start.
param([int]$ProcessId, [string]$Dir, [string]$Keys, [string]$Png)
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Text; using System.Threading; using System.Runtime.InteropServices; using System.Drawing;
public static class V {
  delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32")] static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, StringBuilder l);
  [DllImport("user32", CharSet=CharSet.Unicode, EntryPoint="SendMessageW")] static extern IntPtr SetText(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  struct R { public int l, t, r, b; }
  static string Text(IntPtr h) { var s = new StringBuilder(1000); SendMessageW(h, 13, (IntPtr)1000, s); return s.ToString(); }
  public static string Go(uint pid, string dir, int[] keys, string png) {
    for (int i = 0; i < 300; i++, Thread.Sleep(100)) {
      IntPtr w = IntPtr.Zero;
      EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var s = new StringBuilder(200); GetWindowText(h, s, 200);
        if (p == pid && IsWindowVisible(h) && s.ToString() == "Download a video") w = h; return true; }, IntPtr.Zero);
      if (w == IntPtr.Zero || !IsWindowEnabled(GetDlgItem(w, 1))) continue;
      Thread.Sleep(900);
      foreach (int k in keys) { PostMessageW(GetDlgItem(w, 12), 0x100, (IntPtr)k, (IntPtr)1); PostMessageW(GetDlgItem(w, 12), 0x101, (IntPtr)k, (IntPtr)unchecked((int)0xC0000001)); Thread.Sleep(80); }
      Thread.Sleep(300);
      string name = System.IO.Path.GetFileName(Text(GetDlgItem(w, 14)));
      SetText(GetDlgItem(w, 14), 12, IntPtr.Zero, dir + "\\" + name); Thread.Sleep(200);
      R r; GetWindowRect(w, out r);
      using (var b = new Bitmap(r.r - r.l, r.b - r.t)) using (var g = Graphics.FromImage(b)) { var dc = g.GetHdc(); PrintWindow(w, dc, 2); g.ReleaseHdc(dc); b.Save(png); }
      string o = Text(GetDlgItem(w, 11)) + " | " + Text(GetDlgItem(w, 18)) + " | " + Text(GetDlgItem(w, 19)) + " | " + name;
      PostMessageW(w, 0x111, (IntPtr)1, IntPtr.Zero); return o; }
    return "no window ready"; } }
'@
[Console]::OutputEncoding = [Text.Encoding]::UTF8
[V]::Go($ProcessId, $Dir, [int[]]($Keys -split ','), $Png)
