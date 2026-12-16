package dev.monitor.app;

import android.app.Activity;
import android.os.Bundle;
import android.view.*;

/** Shows the PC's virtual monitor. The surface size (fold state, rotation, window) decides the monitor's resolution. */
public class Main extends Activity implements SurfaceHolder.Callback {
    static { System.loadLibrary("monitor"); }
    static native void setSurface(Surface s, int w, int h, int hz, int dpi);
    static native void touch(int action, int id, float x, float y);

    @Override public void onCreate(Bundle b) {
        super.onCreate(b);
        Window w = getWindow();
        w.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        w.setDecorFitsSystemWindows(false);
        WindowManager.LayoutParams lp = w.getAttributes();
        lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
        w.setAttributes(lp);
        SurfaceView v = new SurfaceView(this);
        v.getHolder().addCallback(this);
        setContentView(v);
        v.setOnTouchListener((x, e) -> onTouch(x, e));
        hideBars();
    }
    @Override public void onWindowFocusChanged(boolean f) { super.onWindowFocusChanged(f); if (f) hideBars(); }
    void hideBars() {
        WindowInsetsController c = getWindow().getInsetsController();
        c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        c.hide(WindowInsets.Type.systemBars());
    }

    @Override public void surfaceCreated(SurfaceHolder h) {}
    @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int hh) {
        // Ask for the panel's fastest mode: inner and cover screens can differ
        float hz = 60;
        for (Display.Mode m : getDisplay().getSupportedModes()) hz = Math.max(hz, m.getRefreshRate());
        h.getSurface().setFrameRate(hz, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT);
        setSurface(h.getSurface(), w, hh, Math.round(hz), getResources().getConfiguration().densityDpi);
    }
    @Override public void surfaceDestroyed(SurfaceHolder h) { setSurface(null, 0, 0, 0, 0); }

    boolean onTouch(View v, MotionEvent e) {
        int a = e.getActionMasked(), i = e.getActionIndex();
        switch (a) {
            case MotionEvent.ACTION_DOWN: v.requestUnbufferedDispatch(e); // deliver moves immediately, not once per frame
            case MotionEvent.ACTION_POINTER_DOWN: touch(0, e.getPointerId(i), e.getX(i), e.getY(i)); break;
            case MotionEvent.ACTION_MOVE: for (int p = 0; p < e.getPointerCount(); p++) touch(1, e.getPointerId(p), e.getX(p), e.getY(p)); break;
            case MotionEvent.ACTION_UP: case MotionEvent.ACTION_POINTER_UP: touch(2, e.getPointerId(i), 0, 0); break;
            case MotionEvent.ACTION_CANCEL: for (int p = 0; p < e.getPointerCount(); p++) touch(2, e.getPointerId(p), 0, 0); break;
        }
        return true;
    }
}
