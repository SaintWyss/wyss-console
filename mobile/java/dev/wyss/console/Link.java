package dev.wyss.console;

import android.content.Context;

/** The Rust side (remote/src/android.rs). Every call but newKey blocks: never on the main thread. */
final class Link {
    static { System.loadLibrary("wyss_remote"); }
    private Link() {}
    static native String newKey();
    static native boolean start(Context context, String key);
    static native void stop();
    static native String pair(String code, String name);
    static native String call(String id, String op, String params);
}
