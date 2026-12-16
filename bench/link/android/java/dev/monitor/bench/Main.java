package dev.monitor.bench;

import android.app.*;
import android.content.*;
import android.hardware.usb.*;
import android.os.*;
import android.util.Log;
import android.view.*;

public class Main extends Activity implements SurfaceHolder.Callback {
    static { System.loadLibrary("bench"); }
    static native void run(Surface s, int accessoryFd);
    static final String PERM = "dev.monitor.bench.PERM";
    static boolean running;
    Surface surface;

    @Override public void onCreate(Bundle b) {
        super.onCreate(b);
        setShowWhenLocked(true); setTurnScreenOn(true);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        WindowManager.LayoutParams lp = getWindow().getAttributes();
        lp.preferredRefreshRate = 120; getWindow().setAttributes(lp);
        SurfaceView v = new SurfaceView(this); v.getHolder().addCallback(this); setContentView(v);
        registerReceiver(new BroadcastReceiver() {
            @Override public void onReceive(Context c, Intent i) { start(); }
        }, new IntentFilter(PERM), Context.RECEIVER_NOT_EXPORTED);
    }
    @Override protected void onNewIntent(Intent i) { super.onNewIntent(i); setIntent(i); start(); }
    @Override public void surfaceCreated(SurfaceHolder h) { surface = h.getSurface(); surface.setFrameRate(120, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT); start(); }
    @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int hh) {}
    @Override public void surfaceDestroyed(SurfaceHolder h) { surface = null; }

    synchronized void start() {
        if (surface == null || running) return;
        int fd = -1;
        UsbManager um = getSystemService(UsbManager.class);
        UsbAccessory[] l = um.getAccessoryList();
        if (l != null && l.length > 0) {
            if (!um.hasPermission(l[0])) {
                Log.i("bench", "requesting accessory permission");
                um.requestPermission(l[0], PendingIntent.getBroadcast(this, 0, new Intent(PERM).setPackage(getPackageName()), PendingIntent.FLAG_MUTABLE));
                return;
            }
            ParcelFileDescriptor p = um.openAccessory(l[0]);
            if (p == null) { Log.e("bench", "openAccessory failed"); return; }
            fd = p.detachFd();
        }
        final int f = fd; final Surface s = surface; running = true;
        new Thread(() -> { android.os.Process.setThreadPriority(-10); run(s, f); running = false; }, "bench").start();
    }
}
