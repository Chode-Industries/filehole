package io.github.chode_industries.filehole;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.content.*;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.*;
import android.provider.MediaStore;
import android.view.WindowManager;
import android.webkit.*;
import java.io.*;
import java.lang.Process;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.*;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.function.Function;
import org.json.*;
import org.junit.*;
import org.junit.runner.RunWith;
import org.robolectric.*;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.*;
import org.robolectric.shadows.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = { 29, 30, 33, 35, 36 }, shadows = MainTest.Heard.class)
public class MainTest {
  /** What the app told its page. */
  static final List<String> told = new CopyOnWriteArrayList<>();
  @Implements(WebView.class) public static class Heard extends ShadowWebView {
    @Override @Implementation protected void evaluateJavascript(String s, ValueCallback<String> back) { told.add(s); if (back != null) back.onReceiveValue("false"); }
  }

  Application app; ActivityController<Main> c; Main main; JSONObject room; final List<JSONObject> news = new ArrayList<>(); int read;
  static Process tracker; static String at; static File bin;

  @BeforeClass public static void once() throws Exception {
    tracker = new ProcessBuilder(System.getProperty("tracker")).start();
    at = new BufferedReader(new InputStreamReader(tracker.getInputStream())).readLine();
    bin = Files.createTempDirectory("lib").toFile();
    File f = new File(bin, "libhole.so"); // the app starts the engine with nothing in its environment, so the tracker's address goes in here
    Files.writeString(f.toPath(), "#!/bin/sh\nFILEHOLE_NO_ROUTER=1 FILEHOLE_TRACKERS=" + at + "," + at + " exec " + System.getProperty("engine") + "\n");
    f.setExecutable(true);
  }
  @AfterClass public static void end() { tracker.destroyForcibly(); }

  @Before public void before() {
    app = RuntimeEnvironment.getApplication(); app.getApplicationInfo().nativeLibraryDir = bin.getPath();
    Main.tapped = null; told.clear(); Shelf.reset(); org.robolectric.util.ReflectionHelpers.setStaticField(Keep.class, "running", false);
    Robolectric.buildContentProvider(Shelf.class).create(MediaStore.AUTHORITY);
  }

  void open() { c = Robolectric.buildActivity(Main.class); c.get().getApplicationInfo().nativeLibraryDir = bin.getPath(); main = c.setup().get(); main.getApplicationInfo().nativeLibraryDir = bin.getPath(); go("ready"); }
  static void idle() { shadowOf(Looper.getMainLooper()).idle(); }
  /** What the page would send. */
  void go(String what, Object... more) { try { Object page = shadowOf(web()).getJavascriptInterface("phone"); page.getClass().getMethod("go", String.class).invoke(page, line(what, more).toString()); } catch (ReflectiveOperationException e) { throw new AssertionError(e); } idle(); }
  WebView web() { return org.robolectric.util.ReflectionHelpers.getField(main, "web"); }
  static JSONObject line(String c, Object... more) { try { JSONObject o = new JSONObject().put("c", c); for (int i = 0; i < more.length; i += 2) o.put((String) more[i], more[i + 1]); return o; } catch (JSONException e) { throw new AssertionError(e); } }
  void hear() throws JSONException {
    idle();
    for (; read < told.size(); read++) { String s = told.get(read); if (!s.startsWith("on(")) continue; JSONObject o = new JSONObject(s.substring(3, s.length() - 1)); if (o.getString("e").equals("room")) room = o; else news.add(o); }
  }
  <T> T until(String what, java.util.concurrent.Callable<T> f) throws Exception { for (long end = System.currentTimeMillis() + 30000; System.currentTimeMillis() < end; Thread.sleep(20)) { hear(); T t = f.call(); if (t != null && !Boolean.FALSE.equals(t)) return t; } throw new AssertionError("waited too long for " + what + ": " + room + news + (h == null ? "" : h.room)); }
  JSONObject next(String e) throws Exception { return until(e, () -> { for (JSONObject o : news) if (o.getString("e").equals(e)) { news.remove(o); return o; } return null; }); }

  /** Somebody else in the room: the engine by itself. */
  static final class Other {
    final Process p; volatile JSONObject room; volatile String link; final File folder;
    Other() throws Exception {
      p = new ProcessBuilder(bin + "/libhole.so").start(); folder = Files.createTempDirectory("other").toFile();
      JSONArray at = new JSONArray(); for (var i : Collections.list(java.net.NetworkInterface.getNetworkInterfaces())) for (var a : Collections.list(i.getInetAddresses())) at.put(a.getHostAddress().split("%")[0]);
      say(line("here", "list", at));
      new Thread(() -> { try (BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream(), StandardCharsets.UTF_8))) { for (String l; (l = r.readLine()) != null; ) { JSONObject o = new JSONObject(l); switch (o.getString("e")) { case "room": room = o; break; case "link": link = o.getString("link"); break; case "find": say(line("found", "n", o.getLong("n"), "list", new JSONArray(List.of("127.0.0.1")))); } } } catch (Exception e) { } }).start();
    }
    synchronized void say(JSONObject o) { try { p.getOutputStream().write((o + "\n").getBytes(StandardCharsets.UTF_8)); p.getOutputStream().flush(); } catch (IOException e) { } }
    String stage() throws JSONException { return room == null ? "" : room.getJSONObject("stage").getString("at"); }
  }
  Other h;
  static JSONObject load(JSONObject room, Function<JSONObject, Boolean> f) throws JSONException { if (room == null) return null; JSONArray l = room.getJSONArray("loads"); for (int i = 0; i < l.length(); i++) if (f.apply(l.getJSONObject(i))) return l.getJSONObject(i); return null; }

  /** In through a tapped link, as the guest. */
  void inside() throws Exception {
    h = new Other(); h.say(line("start", "link", "", "relay", "", "me", "Soggy Lantern", "others", new JSONArray(List.of("Damp Colonel"))));
    until("the other's link", () -> h.room != null && h.room.getString("link").equals("Open"));
    h.say(line("link", "name", "Damp Colonel")); until("the link itself", () -> h.link != null);
    Arrive a = Robolectric.buildActivity(Arrive.class, new Intent(Intent.ACTION_VIEW, Uri.parse(h.link))).create().get();
    assertTrue(a.isFinishing()); Intent next = shadowOf(a).getNextStartedActivity(); assertEquals(Main.class.getName(), next.getComponent().getClassName()); assertNull(next.getData()); assertNull(next.getExtras());
    open();
    assertEquals(h.link, next("tapped").getString("link")); assertNull(Main.tapped); assertNull("nothing opens until Join is pressed", org.robolectric.util.ReflectionHelpers.getField(main, "engine"));
    go("start", "link", h.link);
    String code = until("the code", () -> room != null && room.getJSONObject("stage").getString("at").equals("door") ? room.getJSONObject("stage").getString("code") : null);
    JSONObject k = until("the knock", () -> h.room.getJSONArray("knocks").length() > 0 ? h.room.getJSONArray("knocks").getJSONObject(0) : null);
    h.say(line("letin", "key", k.getString("key"), "code", code));
    until("getting in", () -> room.getJSONObject("stage").getString("at").equals("inside") && h.room.getJSONArray("people").getJSONObject(1).getBoolean("direct"));
  }
  /** Something arrives: a folder with a folder in it. */
  void receive() throws Exception {
    File d = new File(h.folder, "pictures"); new File(d, "lake").mkdirs(); byte[] big = new byte[3_000_000]; new Random(4).nextBytes(big);
    Files.write(new File(d, "a.jpg").toPath(), big); Files.writeString(new File(d, "lake/b.txt").toPath(), "bb");
    h.say(line("send", "paths", new JSONArray(List.of(d.getPath())), "to", new JSONArray(List.of("Damp Colonel")), "note", ""));
    String id = until("the offer", () -> load(room, l -> l.optBoolean("in") && l.optString("state").equals("Offered"))).getString("id");
    go("accept", "id", id, "size", 3_000_002);
    JSONObject s = next("saved"); assertTrue(s.toString(), s.getBoolean("ok")); assertEquals(id, s.getString("id"));
    Map<String, ContentValues> by = new TreeMap<>(); Map<String, Long> ids = new HashMap<>(); Shelf.rows.forEach((n, v) -> { by.put(v.getAsString("relative_path") + "/" + v.getAsString("_display_name"), v); ids.put(v.getAsString("_display_name"), n); });
    assertEquals(Set.of("Download/pictures/a.jpg", "Download/pictures/lake/b.txt"), by.keySet()); for (ContentValues v : by.values()) assertEquals(Integer.valueOf(0), v.getAsInteger("is_pending"));
    assertArrayEquals(big, Files.readAllBytes(new File(Shelf.dir, "row" + ids.get("a.jpg")).toPath()));
    assertEquals("the private copy is gone", 0, new File(app.getNoBackupFilesDir(), "in").list().length);
  }

  @Test public void wholeRoom() throws Exception {
    inside();
    assertEquals(Keep.class.getName(), shadowOf(app).getNextStartedService().getComponent().getClassName());
    receive();
    go("files"); ShadowActivity.IntentForResult i = shadowOf(main).getNextStartedActivityForResult(); while (!Intent.ACTION_OPEN_DOCUMENT.equals(i.intent.getAction())) i = shadowOf(main).getNextStartedActivityForResult();
    android.content.pm.ProviderInfo pics = new android.content.pm.ProviderInfo(); pics.authority = "pics"; pics.grantUriPermissions = true; Robolectric.buildContentProvider(Pictures.class).create(pics);
    ClipData two = ClipData.newRawUri("", Uri.parse("content://pics/1")); two.addItem(new ClipData.Item(Uri.parse("content://pics/2"))); two.addItem(new ClipData.Item(Uri.parse("file:///data/data/x")));
    Intent chosen = new Intent(); chosen.setClipData(two); shadowOf(main).receiveResult(i.intent, Activity.RESULT_OK, chosen);
    JSONObject r = next("ready"); assertEquals(2, r.getInt("count")); assertEquals("2 files", r.getString("name")); assertEquals(10, r.getInt("size"));
    go("send", "ready", r.getInt("id"), "to", new JSONArray(List.of("Soggy Lantern")), "note", "");
    String id = until("their offer", () -> load(h.room, l -> l.optBoolean("in"))).getString("id"); h.say(line("accept", "id", id, "folder", h.folder.getPath()));
    until("their files", () -> load(h.room, l -> l.optBoolean("in") && l.optString("state").equals("Done")));
    List<String> got = new ArrayList<>(); try (var w = Files.walk(h.folder.toPath())) { w.filter(Files::isRegularFile).forEach(p -> got.add(p.getFileName().toString())); }
    assertTrue(got.toString(), got.contains("cat.png") && got.contains(".._cat.png"));
    go("nonsense"); go("accept", "id", "no such", "size", Long.MAX_VALUE / 4); assertTrue(next("say").getString("text").contains("free space"));
    c.pause().stop().destroy();
    until("our leaving", () -> !h.room.getJSONArray("people").getJSONObject(1).getBoolean("here"));
    until("the private copies gone", () -> !new File(app.getNoBackupFilesDir(), "out").exists());
    h.p.destroyForcibly();
  }

  @Test @Config(sdk = { 29, 36 }) public void closesWhenDone() throws Exception {
    inside(); go("whendone", "on", true); receive();
    until("closing by itself", () -> { idle(); return main.isFinishing(); }); assertEquals(2, Shelf.rows.size()); c.destroy(); h.p.destroyForcibly();
  }

  @Test public void opensARoom() throws Exception {
    open(); assertTrue(shadowOf(web()).getLastLoadDataWithBaseURL().data.contains("data:image/svg+xml;base64,"));
    go("name", "n", 7, "taken", new JSONArray()); assertEquals(7, next("name").getInt("n"));
    go("start", "link", "", "relay", "", "me", "Soggy Lantern", "others", new JSONArray(List.of("Damp Colonel")));
    until("the room", () -> room != null && room.getString("link").equals("Open"));
    go("link", "name", "Damp Colonel", "share", false); next("copied"); ClipData d = main.getSystemService(ClipboardManager.class).getPrimaryClip(); assertTrue(d.getItemAt(0).getText().toString().startsWith("filehole:")); assertTrue(d.getDescription().getExtras().getBoolean("android.content.extra.IS_SENSITIVE"));
    go("paste"); assertTrue(next("pasted").getString("text").startsWith("filehole:"));
    go("link", "name", "Damp Colonel", "share", true); until("the share sheet", () -> { Intent n = shadowOf(main).getNextStartedActivity(); return n != null && Intent.ACTION_CHOOSER.equals(n.getAction()); });
    go("link", "name", "Nobody", "share", false); assertEquals(main.getString(R.string.link_not_yet), next("say").getString("text"));
    Bundle b = new Bundle(); c.saveInstanceState(b); b.remove("android:hasCurrentPermissionsRequest"); /* Android's own */ assertTrue(b.keySet().toString(), b.isEmpty());
    go("fresh"); assertNull(org.robolectric.util.ReflectionHelpers.getField(main, "engine")); c.destroy();
  }

  @Test public void quietAndClean() throws Exception {
    File web = new File(app.getDataDir(), "app_webview/Default"); web.mkdirs(); File left = new File(app.getNoBackupFilesDir(), "in/1"); left.mkdirs(); Files.writeString(new File(left, "x").toPath(), "x");
    ContentValues v = new ContentValues(); v.put("is_pending", 1); v.put("_display_name", "half"); app.getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v);
    open(); until("the last room's leftovers gone", () -> !left.exists() && Shelf.rows.isEmpty()); assertFalse(web.exists());
    WebSettings s = web().getSettings(); assertTrue(s.getBlockNetworkLoads()); assertFalse(s.getAllowFileAccess()); assertFalse(s.getAllowContentAccess()); assertFalse(s.getDomStorageEnabled());
    if (Build.VERSION.SDK_INT < 33) assertNotEquals(0, main.getWindow().getAttributes().flags & WindowManager.LayoutParams.FLAG_SECURE);
    c.destroy();
  }

  @Test @Config(sdk = 36) public void findsOnlyLinks() {
    String l = "filehole:#k=" + "A".repeat(43) + "&d=x";
    assertEquals(l, Arrive.find("come in: " + l + " ok")); assertEquals(l, Arrive.find("“" + l + "”")); assertNull(Arrive.find("https://example.com/")); assertNull(Arrive.find("javascript:#k=1")); assertNull(Arrive.find(null)); assertNull(Arrive.find("filehole:#k="));
    for (String bad : new String[] { "..", ".", "", " ", null }) assertEquals("file", io.github.chode_industries.filehole.Files.safe(bad));
    assertEquals(".._.._x", io.github.chode_industries.filehole.Files.safe("../../x")); assertTrue(io.github.chode_industries.filehole.Files.safe("é".repeat(300)).getBytes(StandardCharsets.UTF_8).length <= 200);
  }

  /** Another app with two pictures, the second with a nasty name. */
  public static class Pictures extends ContentProvider {
    @Override public boolean onCreate() { return true; } @Override public String getType(Uri u) { return "image/png"; } @Override public Uri insert(Uri u, ContentValues v) { return null; } @Override public int delete(Uri u, String w, String[] a) { return 0; } @Override public int update(Uri u, ContentValues v, String w, String[] a) { return 0; }
    @Override public Cursor query(Uri u, String[] cols, String w, String[] a, String o) { MatrixCursor c = new MatrixCursor(cols); c.addRow(new Object[] { u.getLastPathSegment().equals("1") ? "cat.png" : "../cat.png" }); return c; }
    @Override public ParcelFileDescriptor openFile(Uri u, String mode) throws FileNotFoundException { try { File f = File.createTempFile("pic", ""); Files.writeString(f.toPath(), "12345"); return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY); } catch (IOException e) { throw new FileNotFoundException(); } }
  }

  /** Android's own list of what's in Downloads, as far as the app uses it. */
  public static class Shelf extends ContentProvider {
    static final Map<Long, ContentValues> rows = Collections.synchronizedMap(new LinkedHashMap<>()); static long last; static File dir;
    static void reset() { rows.clear(); last = 0; dir = null; }
    File file(Uri u) { return new File(dir, "row" + ContentUris.parseId(u)); }
    @Override public boolean onCreate() { try { dir = Files.createTempDirectory("shelf").toFile(); } catch (Exception e) { throw new RuntimeException(e); } return true; }
    @Override public Uri insert(Uri u, ContentValues v) { rows.put(++last, new ContentValues(v)); try { new File(dir, "row" + last).createNewFile(); } catch (Exception e) { } return ContentUris.withAppendedId(u, last); }
    @Override public int update(Uri u, ContentValues v, String w, String[] a) { ContentValues row = rows.get(ContentUris.parseId(u)); if (row == null) return 0; row.putAll(v); return 1; }
    @Override public int delete(Uri u, String w, String[] a) { file(u).delete(); return rows.remove(ContentUris.parseId(u)) == null ? 0 : 1; }
    @Override public Cursor query(Uri u, String[] cols, Bundle q, CancellationSignal s) { return query(u, cols, null, null, null); }
    @Override public Cursor query(Uri u, String[] cols, String w, String[] a, String o) { MatrixCursor c = new MatrixCursor(cols); for (var e : rows.entrySet()) if (e.getValue().getAsInteger("is_pending") == 1) c.addRow(new Object[] { e.getKey() }); return c; }
    @Override public String getType(Uri u) { return null; }
    @Override public ParcelFileDescriptor openFile(Uri u, String mode) throws FileNotFoundException { return ParcelFileDescriptor.open(file(u), ParcelFileDescriptor.parseMode(mode)); }
  }
}
