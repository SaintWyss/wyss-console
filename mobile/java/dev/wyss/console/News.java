package dev.wyss.console;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.SystemClock;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Tells when an agent finished or waits. Its key is another one: it needs no fingerprint, and the
 * computer accepts nothing from it but this question.
 */
public final class News extends Service {
    private static final long LEAST_MS = 3_000;
    private static final String KEY = "news", FIXED = "link", AGENTS = "agents";
    private final Map<String, Thread> threads = new HashMap<>();
    private volatile boolean over;

    private static SharedPreferences store(Context context) { return context.getSharedPreferences("app", MODE_PRIVATE); }

    static String publicId(Context context) {
        String key = store(context).getString(KEY, null);
        return key == null ? "" : Link.publicId(key);
    }

    /** Answers with the public half of the key. */
    static String turnOn(Context context) {
        if (!store(context).contains(KEY)) store(context).edit().putString(KEY, Link.newKey()).commit();
        refresh(context);
        return publicId(context);
    }

    static void turnOff(Context context) {
        store(context).edit().remove(KEY).commit();
        context.stopService(new Intent(context, News.class));
        context.getSystemService(NotificationManager.class).cancelAll();
    }

    /** Starts, or follows a change in the list of computers. */
    static void refresh(Context context) {
        if (!store(context).contains(KEY)) return;
        if (computers(context).isEmpty()) context.stopService(new Intent(context, News.class));
        else try { context.startForegroundService(new Intent(context, News.class)); }
        catch (IllegalStateException notNow) { /* the app starts it the next time it is opened */ }
    }

    private static Map<String, String> computers(Context context) {
        Map<String, String> found = new HashMap<>();
        try {
            JSONArray list = new JSONArray(store(context).getString("computers", "[]"));
            for (int i = 0; i < list.length(); i++) found.put(list.getJSONObject(i).getString("id"), list.getJSONObject(i).getString("name"));
        } catch (JSONException damaged) { /* none */ }
        return found;
    }

    @Override public IBinder onBind(Intent intent) { return null; }

    @Override public int onStartCommand(Intent intent, int flags, int number) {
        NotificationManager notes = getSystemService(NotificationManager.class);
        NotificationChannel fixed = new NotificationChannel(FIXED, "Conexión", NotificationManager.IMPORTANCE_MIN);
        fixed.setShowBadge(false);
        notes.createNotificationChannel(fixed);
        notes.createNotificationChannel(new NotificationChannel(AGENTS, "Agentes", NotificationManager.IMPORTANCE_HIGH));
        Notification note = new Notification.Builder(this, FIXED).setGroup(FIXED).setSmallIcon(R.drawable.notice)
            .setContentTitle("Avisos activados").setOngoing(true).setContentIntent(open(null)).build();
        if (Build.VERSION.SDK_INT >= 34) startForeground(1, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        else startForeground(1, note);
        String key = store(this).getString(KEY, null);
        if (key == null) { stopSelf(); return START_NOT_STICKY; }
        Map<String, String> now = computers(this);
        synchronized (threads) {
            threads.entrySet().removeIf(e -> {
                if (now.containsKey(e.getKey()) && e.getValue().isAlive()) return false;
                e.getValue().interrupt();
                return true;
            });
            for (String id : now.keySet()) {
                if (threads.containsKey(id)) continue;
                Thread thread = new Thread(() -> follow(key, id), "news");
                threads.put(id, thread);
                thread.start();
            }
        }
        return START_STICKY;
    }

    @Override public void onDestroy() {
        over = true;
        synchronized (threads) { for (Thread t : threads.values()) t.interrupt(); }
        new Thread(() -> Link.stop(Link.NEWS)).start();
    }

    private void follow(String key, String computer) {
        Set<String> known = new HashSet<>();
        boolean first = true;
        long pause = 5_000;
        while (!over && !Thread.currentThread().isInterrupted()) {
            long asked = SystemClock.elapsedRealtime();
            try {
                Link.start(Link.NEWS, getApplicationContext(), key);
                JSONObject answer = new JSONObject(Link.call(Link.NEWS, computer, "watch", new JSONObject().put("known", new JSONArray(known)).toString()));
                if (over || Thread.currentThread().isInterrupted()) return;
                JSONObject ok = answer.optJSONObject("ok");
                if (ok != null) {
                    known = show(computer, known, ok.getJSONArray("items"), first);
                    first = false;
                    pause = 5_000;
                    // The computer holds the request until there is news; one that does not must not keep the phone busy.
                    Thread.sleep(Math.max(0, LEAST_MS - (SystemClock.elapsedRealtime() - asked)));
                    continue;
                }
                // Not linked yet, off or out of reach: less and less often, up to five minutes.
                Thread.sleep(pause);
                pause = Math.min(pause * 2, 300_000);
            } catch (InterruptedException stopped) {
                return;
            } catch (JSONException odd) {
                try { Thread.sleep(60_000); } catch (InterruptedException stopped) { return; }
            }
        }
    }

    /** What was already finished when the news begin is not news; what waits for the owner is. */
    private Set<String> show(String computer, Set<String> known, JSONArray items, boolean first) throws JSONException {
        NotificationManager notes = getSystemService(NotificationManager.class);
        Set<String> now = new HashSet<>(), terminals = new HashSet<>();
        for (int i = 0; i < items.length(); i++) {
            JSONObject item = items.getJSONObject(i);
            String key = item.getString("key"), terminal = item.getString("terminal_id");
            if (!key.startsWith(terminal + ":")) continue;
            boolean waits = "waiting".equals(item.getString("kind"));
            now.add(key);
            terminals.add(terminal);
            if (known.contains(key) || first && !waits || Main.visible) continue;
            String text = waits ? "Te espera" : "Terminó";
            JSONObject where = new JSONObject().put("computer", computer).put("terminal", terminal);
            String go = where.toString();
            Notification hidden = new Notification.Builder(this, AGENTS).setSmallIcon(R.drawable.notice).setContentTitle("Wyss Console").setContentText(text).build();
            Notification.Builder note = new Notification.Builder(this, AGENTS).setGroup(AGENTS).setSmallIcon(R.drawable.notice)
                .setContentTitle(item.optString("title", "Terminal")).setContentText(text).setAutoCancel(true)
                .setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(hidden).setContentIntent(open(go));
            // This key can neither read the question nor answer it: the app does, after the fingerprint.
            if (waits) note.addAction(action("Responder", where.put("reply", true).toString())).addAction(action("Abrir", go));
            notes.notify(terminal, 2, note.build());
        }
        for (String key : known) {
            String terminal = key.substring(0, key.indexOf(':'));
            if (!terminals.contains(terminal)) notes.cancel(terminal, 2);
        }
        return now;
    }

    private Notification.Action action(String name, String go) {
        return new Notification.Action.Builder(null, name, open(go)).build();
    }

    private PendingIntent open(String go) {
        Intent intent = new Intent().setClassName(this, "dev.wyss.console.Notice").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        if (go != null) intent.putExtra("go", go);
        return PendingIntent.getActivity(this, go == null ? 0 : go.hashCode(), intent, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }
}
