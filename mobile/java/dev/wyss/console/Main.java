package dev.wyss.console;

import android.Manifest;
import android.app.Activity;
import android.app.KeyguardManager;
import android.app.NotificationManager;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.net.Uri;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.security.UnrecoverableKeyException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONObject;

/** One page from the APK (web/) and the bridge it uses. Nothing here loads anything from the network. */
public final class Main extends Activity {
    private static final String ORIGIN = "https://wyss.invalid/";
    private static final int UNLOCK = 1, CAMERA = 2, NOTICES = 3;
    private static final long KEEP_MS = 60_000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService workers = Executors.newCachedThreadPool();
    /** Starts and stops of the link, one after the other. */
    private final ExecutorService order = Executors.newSingleThreadExecutor();
    private final Runnable forget = () -> key = null;
    private WebView web;
    private FrameLayout frame;
    private Vault vault;
    private SharedPreferences store;
    /** Only while the app is open, and up to a minute after leaving it. */
    private volatile String key;
    /** When the owner left, on the clock that also runs while the phone sleeps: `forget` waits on one that stops. */
    private long left;
    private boolean asking, ready;
    /** Whether the owner is looking at the app: then there is nothing to notify. */
    static volatile boolean visible;
    /** The terminal of the notification that was touched. */
    private String go;
    private PermissionRequest camera;

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false);
        else getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if (Build.VERSION.SDK_INT >= 29) getWindow().setNavigationBarContrastEnforced(false);
        vault = new Vault(this);
        store = getSharedPreferences("app", MODE_PRIVATE);
        web = new WebView(this);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setMediaPlaybackRequiresUserGesture(false);
        web.setWebViewClient(new Pages());
        web.setWebChromeClient(new WebChromeClient() {
            @Override public void onPermissionRequest(PermissionRequest request) {
                boolean video = request.getResources().length == 1 && PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(request.getResources()[0]);
                if (!video || !ORIGIN.equals(request.getOrigin().toString())) request.deny();
                else if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) request.grant(request.getResources());
                else { camera = request; requestPermissions(new String[] { Manifest.permission.CAMERA }, CAMERA); }
            }
        });
        web.addJavascriptInterface(new Bridge(), "Phone");
        web.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                Insets edge = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                view.setPadding(0, 0, 0, 0);
                frame.setPadding(edge.left, edge.top, edge.right, edge.bottom);
                return WindowInsets.CONSUMED;
            }
            return insets;
        });
        frame = new FrameLayout(this);
        look();
        frame.setFitsSystemWindows(Build.VERSION.SDK_INT < 30);
        frame.addView(web);
        setContentView(frame);
        go = noticed(getIntent());
        web.loadUrl(ORIGIN + "index.html");
    }

    /** The page paints itself; its text size and what surrounds it do not. The color is that of the theme chosen in it. */
    private void look() {
        // Not with textZoom: it would also stretch the terminal, which measures its own letters.
        web.getSettings().setTextZoom(100);
        tell("text", String.valueOf(getResources().getConfiguration().fontScale));
        String chosen = store.getString("ground", "");
        int ground = chosen.isEmpty() ? getColor(R.color.ground) : android.graphics.Color.parseColor(chosen);
        boolean bright = chosen.isEmpty() ? getResources().getBoolean(R.bool.light_bars) : store.getBoolean("light", false);
        frame.setBackgroundColor(ground);
        web.setBackgroundColor(ground);
        int light = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR, now = getWindow().getDecorView().getSystemUiVisibility();
        getWindow().getDecorView().setSystemUiVisibility(bright ? now | light : now & ~light);
    }

    @Override public void onConfigurationChanged(Configuration now) {
        super.onConfigurationChanged(now);
        look();
    }

    /** The terminal of a notification. The name is that of the entry other apps cannot start. */
    private String noticed(Intent intent) {
        return intent.getComponent() != null && intent.getComponent().getClassName().endsWith(".Notice") ? intent.getStringExtra("go") : null;
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        go = noticed(intent);
        // To answer, always the fingerprint, even within the minute the key is kept.
        if (go != null && go.contains("\"reply\":true")) {
            key = null;
            order.execute(() -> Link.stop(Link.APP));
            if (visible) unlock();
        } else if (key != null && visible) connect();
    }

    private final class Pages extends WebViewClient {
        @Override public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            String url = request.getUrl().toString(), name = url.startsWith(ORIGIN) ? url.substring(ORIGIN.length()) : "";
            if (name.matches("[a-z-]+\\.(html|js|css|woff2)")) {
                String type = name.endsWith("html") ? "text/html" : name.endsWith("js") ? "text/javascript" : name.endsWith("css") ? "text/css" : "font/woff2";
                try {
                    return new WebResourceResponse(type, "utf-8", getAssets().open(name));
                } catch (IOException missing) { /* below */ }
            }
            return new WebResourceResponse("text/plain", "utf-8", 404, "Not found", null, new ByteArrayInputStream(new byte[0]));
        }
        @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) { return true; }
        @Override public void onPageFinished(WebView view, String url) { ready = true; look(); if (key != null) connect(); else tell("locked", ""); }
    }

    private void tell(String event, String detail) {
        main.post(() -> { if (ready) web.evaluateJavascript("app.event(" + JSONObject.quote(event) + "," + JSONObject.quote(detail) + ")", null); });
    }

    private void unlock() {
        if (asking || key != null) return;
        KeyguardManager guard = getSystemService(KeyguardManager.class);
        Intent intent = guard.isDeviceSecure() ? guard.createConfirmDeviceCredentialIntent("Wyss Console", "Desbloqueá para usar tus terminales") : null;
        if (intent == null) { tell("no_lock", ""); return; }
        asking = true;
        // Android draws its prompt over this window: nothing may be read behind it.
        web.setVisibility(View.INVISIBLE);
        tell("covered", "");
        startActivityForResult(intent, UNLOCK);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        if (request != UNLOCK) return;
        asking = false;
        web.setVisibility(View.VISIBLE);
        if (result != RESULT_OK) { tell("locked", ""); return; }
        try {
            key = vault.open();
            left = SystemClock.elapsedRealtime();
            connect();
        } catch (KeyPermanentlyInvalidatedException | UnrecoverableKeyException gone) {
            try { vault.reset(); } catch (Exception ignored) { /* the next unlock tries again */ }
            store.edit().remove("computers").commit();
            News.turnOff(this);
            tell("key_lost", "");
        } catch (Exception failed) {
            tell("locked", "retry");
        }
    }

    private void connect() {
        String now = key;
        if (now == null || !visible) return;
        order.execute(() -> tell(Link.start(Link.APP, getApplicationContext(), now) ? "open" : "locked", ""));
        if (go != null) { tell("go", go); go = null; }
    }

    @Override protected void onStart() {
        super.onStart();
        visible = true;
        main.removeCallbacks(forget);
        if (SystemClock.elapsedRealtime() - left > KEEP_MS) key = null;
        if (key != null) connect(); else unlock();
    }

    @Override protected void onStop() {
        super.onStop();
        visible = false;
        left = SystemClock.elapsedRealtime();
        tell("closed", "");
        // Leaving closes the link: the computer gets its terminal size back at once.
        order.execute(() -> Link.stop(Link.APP));
        main.postDelayed(forget, KEEP_MS);
    }

    @Override protected void onDestroy() {
        super.onDestroy();
        key = null;
        order.shutdown();
        workers.shutdown();
        web.destroy();
    }

    @Override public void onRequestPermissionsResult(int request, String[] names, int[] results) {
        if (request == NOTICES) { notices(); return; }
        if (request != CAMERA || camera == null) return;
        if (results.length == 1 && results[0] == PackageManager.PERMISSION_GRANTED) camera.grant(camera.getResources());
        else camera.deny();
        camera = null;
    }

    /** Turns the news on when Android lets them through, asking first for what is missing. */
    private void notices() {
        if (!getSystemService(NotificationManager.class).areNotificationsEnabled()) { tell("notices", "refused"); return; }
        PowerManager power = getSystemService(PowerManager.class);
        if (!power.isIgnoringBatteryOptimizations(getPackageName())) {
            // Without it Android cuts the network off a while after the screen goes dark.
            try { startActivity(new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + getPackageName()))); }
            catch (ActivityNotFoundException none) { /* the news still work with the screen on */ }
        }
        tell("notices", News.turnOn(this));
    }

    @Override public void onBackPressed() {
        web.evaluateJavascript("app.back()", handled -> { if (!"true".equals(handled)) moveTaskToBack(true); });
    }

    /** What the page may ask for. Answers come back through `app.answer(number, json)`. */
    private final class Bridge {
        private void answer(int number, java.util.concurrent.Callable<String> work) {
            workers.execute(() -> {
                String result;
                try { result = work.call(); } catch (Exception e) { result = "{\"err\":{\"code\":\"failed\"}}"; }
                String json = result;
                main.post(() -> web.evaluateJavascript("app.answer(" + number + "," + JSONObject.quote(json) + ")", null));
            });
        }
        @JavascriptInterface public void call(int number, String id, String op, String params) {
            // Nothing is typed from behind the lock or another app.
            answer(number, () -> "term_write".equals(op) && (key == null || !visible) ? "{\"err\":{\"code\":\"locked\"}}" : Link.call(Link.APP, id, op, params));
        }
        @JavascriptInterface public void pair(int number, String code) { answer(number, () -> Link.pair(code, Build.MANUFACTURER + " " + Build.MODEL)); }
        /** What the computer shows of this phone's key, for the owner to compare. */
        @JavascriptInterface public String check() {
            String now = key, id = now == null ? "" : Link.publicId(now);
            return id.length() < 6 ? "" : id.substring(0, 6).toUpperCase(java.util.Locale.ROOT);
        }
        @JavascriptInterface public String computers() { return store.getString("computers", "[]"); }
        @JavascriptInterface public boolean saveComputers(String json) {
            boolean saved = store.edit().putString("computers", json).commit();
            main.post(() -> News.refresh(Main.this));
            return saved;
        }
        /** The public half of the key for the news, or nothing when they are off. */
        @JavascriptInterface public String watcher() { return News.publicId(Main.this); }
        @JavascriptInterface public void notices(boolean on) {
            main.post(() -> {
                if (!on) { News.turnOff(Main.this); tell("notices", ""); }
                else if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
                    requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, NOTICES);
                else Main.this.notices();
            });
        }
        @JavascriptInterface public void copy(String text) {
            main.post(() -> getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Wyss Console", text)));
        }
        /** The color around the page, or nothing for that of the system. */
        @JavascriptInterface public void ground(String color, boolean light) {
            if (!color.isEmpty() && !color.matches("#[0-9a-f]{6}")) return;
            store.edit().putString("ground", color).putBoolean("light", light).apply();
            main.post(Main.this::look);
        }
        @JavascriptInterface public String version() { return String.valueOf(Update.installed(Main.this)); }
        /** Takes the app from a computer and hands it to Android, which asks before installing it. */
        @JavascriptInterface public void update(int number, String id, double size) {
            answer(number, () -> Update.fetch(getApplicationContext(), id, (long) size, done -> tell("update", String.valueOf(done))));
        }
        /** Back to what the owner was doing before answering a notification. */
        @JavascriptInterface public void leave() { main.post(() -> moveTaskToBack(true)); }
        @JavascriptInterface public void unlock() { main.post(Main.this::unlock); }
    }
}
