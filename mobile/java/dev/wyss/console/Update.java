package dev.wyss.console;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import android.util.Base64;
import android.widget.Toast;
import java.io.IOException;
import java.io.OutputStream;
import java.util.function.IntConsumer;
import org.json.JSONObject;

/** The app takes its next version from a linked computer. Android only accepts one signed with the
 * same key, and asks the owner before installing it. */
public final class Update extends BroadcastReceiver {
    private static final long MAX = 64 << 20;
    private static final int TRIES = 3;

    static long installed(Context context) {
        try {
            PackageInfo info = context.getPackageManager().getPackageInfo(context.getPackageName(), 0);
            return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
        } catch (Exception impossible) { return Long.MAX_VALUE; }
    }

    static String fetch(Context context, String computer, long size, IntConsumer progress) throws Exception {
        if (!context.getPackageManager().canRequestPackageInstalls()) {
            // Before downloading: Android may close the app when the owner allows it.
            context.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + context.getPackageName())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return error("no_permission");
        }
        if (size <= 0 || size > MAX) return error("download");
        PackageInstaller installer = context.getPackageManager().getPackageInstaller();
        // What was left half way by an app that was closed.
        for (PackageInstaller.SessionInfo old : installer.getMySessions()) installer.abandonSession(old.getSessionId());
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        // Only this app: a computer cannot use its update to bring another one.
        params.setAppPackageName(context.getPackageName());
        params.setSize(size);
        int id = installer.createSession(params);
        boolean handed = false;
        try (PackageInstaller.Session session = installer.openSession(id)) {
            try (OutputStream out = session.openWrite("app", 0, size)) {
                for (long done = 0; done < size; ) {
                    byte[] piece = piece(computer, done);
                    if (piece.length == 0 || piece.length > size - done) throw new IOException("size");
                    out.write(piece);
                    done += piece.length;
                    progress.accept((int) (100 * done / size));
                }
                session.fsync(out);
            }
            Intent result = new Intent(context, Update.class);
            int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
            session.commit(PendingIntent.getBroadcast(context, 0, result, flags).getIntentSender());
            handed = true;
        } catch (IOException cut) {
            return error("download");
        } finally {
            if (!handed) installer.abandonSession(id);
        }
        return "{\"ok\":null}";
    }

    /** Reading changes nothing at the computer: a piece that was lost is asked for again. */
    private static byte[] piece(String computer, long from) throws Exception {
        for (int i = 0; i < TRIES && Main.visible; i++) {
            JSONObject answer = new JSONObject(Link.call(Link.APP, computer, "app_read", "{\"from\":" + from + "}"));
            if (answer.has("ok")) return Base64.decode(answer.getString("ok"), Base64.DEFAULT);
        }
        throw new IOException("cut");
    }

    private static String error(String code) { return "{\"err\":{\"code\":\"" + code + "\"}}"; }

    /** What Android says of an installation. */
    @Override public void onReceive(Context context, Intent intent) {
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirm != null) context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } else if (status != PackageInstaller.STATUS_SUCCESS && status != PackageInstaller.STATUS_FAILURE_ABORTED) {
            Toast.makeText(context, "Android no pudo instalar la versión nueva.", Toast.LENGTH_LONG).show();
        }
    }
}
