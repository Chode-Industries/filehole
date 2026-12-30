package io.github.chode_industries.filehole;

import android.content.Context;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.TreeSet;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

/**
 * The room itself: the same program as on computers, built for phones. It's started from the app's installed files and spoken
 * to in lines of JSON. It can't see names or network addresses on Android, so this looks them up for it.
 */
final class Engine {
  interface Hears { void heard(Engine from, JSONObject line); void ended(Engine from); }

  private final Process program;
  private final OutputStream to;
  private final Hears hears;
  private final ScheduledExecutorService writer = Executors.newSingleThreadScheduledExecutor();
  private final ExecutorService names = Executors.newCachedThreadPool();
  private List<String> here = Collections.emptyList();

  Engine(Context c, Hears hears) throws IOException {
    this.hears = hears;
    ProcessBuilder b = new ProcessBuilder(new File(c.getApplicationInfo().nativeLibraryDir, "libhole.so").getPath());
    b.environment().clear();
    b.environment().put("TMPDIR", c.getNoBackupFilesDir().getPath()); // for Tor, while it's on
    program = b.redirectError(new File("/dev/null")).start();
    to = program.getOutputStream();
    writer.scheduleWithFixedDelay(this::addresses, 0, 4, TimeUnit.SECONDS);
    Thread t = new Thread(this::listen, "engine");
    t.setDaemon(true);
    t.start();
  }

  void say(JSONObject line) {
    try { writer.execute(() -> write(line)); } catch (RejectedExecutionException e) { /* it's over */ }
  }

  /** Its line closes. The engine tells the others, and ends within three seconds. */
  void close() {
    try {
      writer.execute(() -> { try { to.close(); } catch (IOException e) { /* it was gone already */ } });
      writer.schedule(program::destroyForcibly, 5, TimeUnit.SECONDS);
    } catch (RejectedExecutionException e) { /* it's over */ }
  }

  private void write(JSONObject line) {
    try {
      to.write((line + "\n").getBytes(StandardCharsets.UTF_8));
      to.flush();
    } catch (IOException e) { /* listen() notices */ }
  }

  private void listen() {
    try (BufferedReader in = new BufferedReader(new InputStreamReader(program.getInputStream(), StandardCharsets.UTF_8))) {
      for (String l; (l = in.readLine()) != null; ) {
        try {
          JSONObject o = new JSONObject(l);
          if (o.optString("e").equals("find")) names.execute(() -> find(o)); else hears.heard(this, o);
        } catch (JSONException | RejectedExecutionException e) { /* never from our own engine */ }
      }
    } catch (IOException e) { /* the same as its end */ }
    names.shutdown();
    writer.shutdownNow();
    program.destroyForcibly();
    hears.ended(this);
  }

  private void find(JSONObject question) {
    JSONArray list = new JSONArray();
    try { for (InetAddress a : InetAddress.getAllByName(question.optString("name"))) list.put(plain(a)); } catch (IOException | RuntimeException e) { /* an empty answer */ }
    try { say(new JSONObject().put("c", "found").put("n", question.optLong("n")).put("list", list)); } catch (JSONException e) { throw new AssertionError(e); }
  }

  // This phone's own addresses. They change when it moves between Wi-Fi and mobile data.
  private void addresses() {
    TreeSet<String> now = new TreeSet<>();
    try {
      for (NetworkInterface i : Collections.list(NetworkInterface.getNetworkInterfaces()))
        if (i.isUp()) for (InetAddress a : Collections.list(i.getInetAddresses())) if (!a.isLoopbackAddress() && !a.isLinkLocalAddress()) now.add(plain(a));
    } catch (IOException | RuntimeException e) { return; } // no news
    List<String> l = new ArrayList<>(now);
    if (l.equals(here)) return;
    here = l;
    try { write(new JSONObject().put("c", "here").put("list", new JSONArray(l))); } catch (JSONException e) { throw new AssertionError(e); }
  }

  private static String plain(InetAddress a) {
    String s = a.getHostAddress();
    int zone = s.indexOf('%');
    return zone < 0 ? s : s.substring(0, zone);
  }
}
