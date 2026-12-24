package dev.wyss.console;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** The news go on after a restart of the phone or an update of the app. */
public final class Boot extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent intent) { News.refresh(context); }
}
