package dev.wyss.console;

import android.content.Context;

/** The Rust side (remote/src/android.rs). Every call but newKey blocks: never on the main thread. */
final class Link {
    static { System.loadLibrary("wyss_remote"); }
    /** The app's link, sealed behind the fingerprint, and the one that only hears the news. */
    static final int APP = 0, NEWS = 1;
    private Link() {}
    static native String newKey();
    static native String publicId(String key);
    static native boolean start(int link, Context context, String key);
    static native void stop(int link);
    static native String pair(String code, String name);
    static native String call(int link, String id, String op, String params);
}
