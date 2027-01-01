using System.Runtime.InteropServices;

namespace DiveCrate;

internal static class MonitorLayout
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct PixelRect
    {
        public int Left, Top, Right, Bottom;
        public int Width => Right - Left;
        public int Height => Bottom - Top;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct MonitorInfo
    {
        public int Size;
        public PixelRect Monitor, Work;
        public uint Flags;
    }

    [DllImport("user32.dll")]
    static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);

    [DllImport("user32.dll", EntryPoint = "GetMonitorInfoW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool GetMonitorInfo(IntPtr monitor, ref MonitorInfo info);

    [DllImport("user32.dll")]
    static extern uint GetDpiForWindow(IntPtr window);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool GetWindowRect(IntPtr window, out PixelRect bounds);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);

    internal static bool TryGetWorkArea(IntPtr window, out PixelRect work, out double scale)
    {
        var info = new MonitorInfo { Size = Marshal.SizeOf<MonitorInfo>() };
        var monitor = MonitorFromWindow(window, 2); // nearest monitor
        var dpi = GetDpiForWindow(window);
        work = default;
        scale = 1;
        if (monitor == IntPtr.Zero || dpi == 0 || !GetMonitorInfo(monitor, ref info)) return false;
        work = info.Work;
        scale = dpi / 96.0;
        return true;
    }

    internal static void KeepInWorkArea(IntPtr window, PixelRect work, double width, double height, double scale)
    {
        if (!GetWindowRect(window, out var bounds)) return;
        int x = Math.Clamp(bounds.Left, work.Left, Math.Max(work.Left, work.Right - (int)(width * scale)));
        int y = Math.Clamp(bounds.Top, work.Top, Math.Max(work.Top, work.Bottom - (int)(height * scale)));
        if (x != bounds.Left || y != bounds.Top)
            SetWindowPos(window, IntPtr.Zero, x, y, 0, 0, 0x0015); // preserve size, z-order and activation
    }
}
