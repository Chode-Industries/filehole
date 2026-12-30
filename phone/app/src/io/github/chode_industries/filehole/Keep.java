package io.github.chode_industries.filehole;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.wifi.WifiManager;
import android.os.IBinder;
import android.os.PowerManager;

/** Keeps the room going while the app is in the background or the screen is off. Its notification names nobody and nothing. */
public final class Keep extends Service {
  private static boolean wanted, running;
  private static Keep now;
  private PowerManager.WakeLock awake;
  private WifiManager.WifiLock radio;

  static void set(Context context, boolean on) {
    wanted = on;
    if (!on) { if (now != null) now.stop(); return; }
    if (running) return;
    try {
      context.startForegroundService(new Intent(context, Keep.class));
      running = true;
    } catch (IllegalStateException e) { /* not allowed from the background: Main tries again when it's in front */ }
  }

  @Override public int onStartCommand(Intent intent, int flags, int id) {
    now = this;
    getSystemService(NotificationManager.class).createNotificationChannel(new NotificationChannel("room", getString(R.string.channel), NotificationManager.IMPORTANCE_LOW));
    Notification n = new Notification.Builder(this, "room").setSmallIcon(R.drawable.notice).setContentTitle(getString(R.string.app_name)).setContentText(getString(R.string.notice))
        .setContentIntent(PendingIntent.getActivity(this, 0, Main.front(this), PendingIntent.FLAG_IMMUTABLE)).setOngoing(true).setShowWhen(false).setLocalOnly(true).setCategory(Notification.CATEGORY_SERVICE).build();
    try {
      startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
      if (awake == null) {
        awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "filehole:room");
        awake.acquire(6 * 3600 * 1000L);
        // Otherwise the Wi-Fi radio naps between packets, which is slow for a file.
        radio = getSystemService(WifiManager.class).createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "filehole:room");
        radio.acquire();
      }
    } catch (IllegalStateException e) { stop(); }
    if (!wanted) stop(); // it was over before Android got round to starting it
    return START_NOT_STICKY;
  }

  // Android 15 and later give each app six hours of this a day. The room stays open, but may stall in the background.
  @Override public void onTimeout(int id, int type) { stop(); }

  private void stop() {
    running = false;
    now = null;
    sleep();
    stopForeground(STOP_FOREGROUND_REMOVE);
    stopSelf();
  }

  private void sleep() {
    if (awake != null && awake.isHeld()) awake.release();
    awake = null;
    if (radio != null && radio.isHeld()) radio.release();
    radio = null;
  }

  @Override public void onDestroy() {
    sleep();
    if (now == this) { now = null; running = false; }
    super.onDestroy();
  }

  @Override public IBinder onBind(Intent intent) { return null; }
}
