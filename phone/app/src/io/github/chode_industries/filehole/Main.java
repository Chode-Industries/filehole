package io.github.chode_industries.filehole;

import android.Manifest;
import android.app.Activity;
import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PersistableBundle;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.webkit.ConsoleMessage;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.TextView;
import android.window.OnBackInvokedDispatcher;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** The one screen. It passes what's pressed to the engine and what the engine says to the page, and moves files in and out. */
public final class Main extends Activity implements Engine.Hears {
  static String tapped; // a link that was tapped or shared, in memory only
  private static final int FILES = 1, FOLDER = 2, NOTICES = 3;
  private static final String HOME = "https://page.invalid/";

  private static final class Coming { File folder; boolean given, busy; }

  private final Handler main = new Handler(Looper.getMainLooper());
  private final ExecutorService mover = Executors.newSingleThreadExecutor();
  private final Map<String, Coming> coming = new HashMap<>();
  private Files files;
  private WebView web;
  private Engine engine;
  private boolean live, asked, closing, page;
  private int moving, made;
  private volatile int copying; // which copy is wanted, 0: none

  /** Brings the app to the front as its icon does. */
  static Intent front(Context c) { return new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setClass(c, Main.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK); }

  @Override protected void onCreate(Bundle state) {
    super.onCreate(state);
    if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false); else getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE); // keeps the room's picture off the recent apps screen
    files = new Files(this);
    mover.execute(files::sweep);
    Files.wipe(new File(getDataDir(), "app_webview")); // nothing of the last room's should be there. Now it can't be.
    Files.wipe(getCacheDir());
    try {
      web = new Page(this);
      dress();
      setContentView(web);
      web.loadDataWithBaseURL(HOME, words(), "text/html", "utf-8", null);
    } catch (RuntimeException | IOException e) { // no web view on this phone, or it's being updated right now
      TextView t = new TextView(this);
      t.setText(R.string.no_webview);
      t.setPadding(48, 96, 48, 48);
      setContentView(t);
      return;
    }
    if (Build.VERSION.SDK_INT >= 30) {
      getWindow().setDecorFitsSystemWindows(false);
      findViewById(android.R.id.content).setOnApplyWindowInsetsListener((v, all) -> { // clear of the status bar, the camera hole, the gesture bar and the keyboard
        Insets i = all.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
        v.setPadding(i.left, i.top, i.right, i.bottom);
        return WindowInsets.CONSUMED;
      });
    }
    if (Build.VERSION.SDK_INT >= 33) getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::back);
  }

  /** A web view whose keyboard learns nothing from what's typed. */
  static final class Page extends WebView {
    Page(Context c) { super(c); }

    @Override public InputConnection onCreateInputConnection(EditorInfo info) {
      InputConnection c = super.onCreateInputConnection(info);
      info.imeOptions |= EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
      return c;
    }
  }

  private String words() throws IOException {
    try (InputStream i = getAssets().open("index.html")) {
      java.io.ByteArrayOutputStream all = new java.io.ByteArrayOutputStream();
      byte[] b = new byte[1 << 16];
      for (int n; (n = i.read(b)) > 0; ) all.write(b, 0, n);
      return new String(all.toByteArray(), StandardCharsets.UTF_8);
    }
  }

  // The page comes from inside the app, and nothing it asks for ever goes out.
  private void dress() {
    WebSettings s = web.getSettings();
    s.setJavaScriptEnabled(true); // the page is a program
    s.setBlockNetworkLoads(true);
    s.setAllowFileAccess(false);
    s.setAllowContentAccess(false);
    s.setCacheMode(WebSettings.LOAD_NO_CACHE);
    s.setDomStorageEnabled(false);
    s.setGeolocationEnabled(false);
    s.setSupportMultipleWindows(false);
    CookieManager.getInstance().setAcceptCookie(false);
    web.setBackgroundColor(getColor(R.color.ground));
    web.setOverScrollMode(View.OVER_SCROLL_NEVER);
    web.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
    if (Build.VERSION.SDK_INT >= 30) web.setImportantForContentCapture(View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS);
    web.addJavascriptInterface(new Object() { @JavascriptInterface public void go(String line) { main.post(() -> pressed(line)); } }, "phone");
    web.setWebViewClient(new WebViewClient() {
      @Override public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) { return true; }
      @Override public WebResourceResponse shouldInterceptRequest(WebView v, WebResourceRequest r) { return "data".equals(r.getUrl().getScheme()) ? null : new WebResourceResponse("text/plain", "utf-8", 403, "Refused", null, new ByteArrayInputStream(new byte[0])); }
      @Override public boolean onRenderProcessGone(WebView v, RenderProcessGoneDetail d) { finishAndRemoveTask(); return true; } // onDestroy closes the room
    });
    web.setWebChromeClient(new WebChromeClient() {
      @Override public boolean onConsoleMessage(ConsoleMessage m) { return true; } // keeps the page's words out of the phone's log
      @Override public void onPermissionRequest(PermissionRequest r) { r.deny(); }
    });
  }

  // ---- To the page ----

  private void tell(JSONObject o) { if (web != null && page) web.evaluateJavascript("on(" + o.toString().replace("\u2028", "\\u2028").replace("\u2029", "\\u2029") + ")", null); }

  private static JSONObject line(String key, String kind, Object... more) {
    try {
      JSONObject o = new JSONObject().put(key, kind);
      for (int i = 0; i < more.length; i += 2) o.put((String) more[i], more[i + 1]);
      return o;
    } catch (JSONException e) { throw new AssertionError(e); }
  }

  private void say(int text) { tell(line("e", "say", "text", getString(text))); }

  // ---- What's pressed ----

  private void pressed(String text) {
    JSONObject o;
    try { o = new JSONObject(text); } catch (JSONException e) { return; }
    String id = o.optString("id");
    switch (o.optString("c")) {
      case "ready": page = true; arrived(); break;
      case "fresh": fresh(); break;
      case "name": if (engine()) engine.say(o); break;
      case "start": start(o); break;
      case "paste": paste(); break;
      case "files": pick(new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), FILES); break;
      case "folder": pick(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), FOLDER); break;
      case "drop": copying = 0; break;
      case "send": send(o); break;
      case "accept": accept(id, o.optLong("size")); break;
      case "retry": { Coming c = coming.get(id); if (c != null) give(id, c); break; }
      case "downloads": pick(new Intent(DownloadManager.ACTION_VIEW_DOWNLOADS), 0); break;
      default: if (engine != null) engine.say(o); // the engine takes only what it knows
    }
  }

  private boolean engine() {
    if (engine == null) try { engine = new Engine(this, this); } catch (IOException e) { say(R.string.no_engine); }
    return engine != null;
  }

  private void start(JSONObject how) {
    if (!engine()) { tell(line("e", "failed", "why", getString(R.string.no_engine))); return; }
    live = true;
    closing = false;
    engine.say(how);
    Keep.set(this, true);
    if (asked || Build.VERSION.SDK_INT < 33) return;
    asked = true; // once. Everything works without it, only the notification stays away.
    if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, NOTICES);
  }

  /** Back at the start: whatever was going on is over. */
  private void fresh() {
    quit();
    copying = 0;
    coming.clear();
    tried.clear();
    if (moving == 0) mover.execute(() -> { Files.wipe(files.in); Files.wipe(files.out); });
  }

  private void quit() {
    if (engine != null) engine.close();
    engine = null;
    live = false;
    if (moving == 0) Keep.set(this, false);
  }

  private void paste() {
    ClipData d = getSystemService(ClipboardManager.class).getPrimaryClip();
    CharSequence text = d == null || d.getItemCount() == 0 ? null : d.getItemAt(0).getText();
    String link = Arrive.find(text);
    if (link == null) say(R.string.no_link); else tell(line("e", "pasted", "text", link));
  }

  private void arrived() {
    if (!page || tapped == null) return;
    tell(line("e", "tapped", "link", tapped));
    tapped = null;
  }

  private void pick(Intent i, int code) {
    try { if (code == 0) startActivity(i); else startActivityForResult(i, code); } catch (ActivityNotFoundException e) { say(R.string.no_picker); }
  }

  // ---- Sending ----

  @Override protected void onActivityResult(int code, int result, Intent data) {
    if (result != RESULT_OK || data == null || (code != FILES && code != FOLDER)) return;
    List<Uri> uris = new ArrayList<>();
    ClipData many = data.getClipData();
    if (many != null) for (int i = 0; i < many.getItemCount(); i++) uris.add(many.getItemAt(i).getUri()); else uris.add(data.getData());
    uris.removeIf(u -> u == null || !"content".equals(u.getScheme())); // a file:// address could name this app's own files
    if (uris.isEmpty()) return;
    int mine = copying = ++made;
    File to = new File(files.out, String.valueOf(mine));
    tell(line("e", "copying", "done", 0));
    mover.execute(() -> {
      long[] told = { 0 };
      Files.Count count = n -> {
        long now = android.os.SystemClock.uptimeMillis();
        if (now - told[0] > 300) { told[0] = now; main.post(() -> { if (copying == mine) tell(line("e", "copying", "done", n)); }); }
        return copying == mine;
      };
      try {
        if (!to.mkdirs()) throw new IOException();
        if (code == FOLDER) files.takeFolder(uris.get(0), to, count); else files.take(uris, to, count);
        long[] all = Files.measure(to);
        File[] top = to.listFiles();
        String name = top.length == 1 ? top[0].getName() : top.length + " files";
        main.post(() -> { if (copying == mine) tell(line("e", "ready", "id", mine, "name", name, "size", all[0], "count", all[1])); });
      } catch (IOException e) {
        boolean full = files.room() < 50 << 20;
        Files.wipe(to);
        main.post(() -> { if (copying == mine) tell(line("e", "notready", "why", getString(full ? R.string.full : R.string.unreadable))); });
      }
    });
  }

  private void send(JSONObject o) {
    File[] top = new File(files.out, String.valueOf(o.optInt("ready"))).listFiles();
    copying = 0;
    if (engine == null || top == null) return;
    JSONArray paths = new JSONArray();
    for (File f : top) paths.put(f.getPath());
    engine.say(line("c", "send", "paths", paths, "to", o.optJSONArray("to"), "note", o.optString("note")));
  }

  // ---- Receiving ----

  private void accept(String id, long size) {
    if (engine == null) return;
    if (files.room() < 2 * size + (50 << 20)) { say(R.string.no_room); return; } // once in the app, once in Downloads
    Coming c = new Coming();
    c.folder = new File(files.in, String.valueOf(++made));
    if (!c.folder.mkdirs()) { say(R.string.full); return; }
    coming.put(id, c);
    engine.say(line("c", "accept", "id", id, "folder", c.folder.getPath()));
  }

  /** Something arrived whole: out to Downloads with it. */
  private void give(String id, Coming c) {
    if (c.given || c.busy) return;
    c.busy = true;
    moving++;
    tell(line("e", "exporting", "on", true));
    mover.execute(() -> {
      boolean ok = true;
      try { files.give(c.folder); Files.wipe(c.folder); } catch (IOException e) { ok = false; }
      boolean fine = ok, full = !ok && files.room() < 50 << 20;
      main.post(() -> {
        c.busy = false;
        c.given = fine;
        moving--;
        tell(line("e", "saved", "id", id, "ok", fine, "why", fine ? "" : getString(full ? R.string.full : R.string.not_saved)));
        if (moving > 0) return;
        tell(line("e", "exporting", "on", false));
        if (!live) Keep.set(this, false);
        if (closing && fine) finishAndRemoveTask();
      });
    });
  }

  // ---- What the engine says. On its own thread, except inside main.post. ----

  @Override public void heard(Engine from, JSONObject o) { main.post(() -> { if (from == engine) heard(o); }); }
  @Override public void ended(Engine from) { main.post(() -> { if (from != engine) return; engine = null; live = false; if (moving == 0) Keep.set(this, false); tell(line("e", "ended")); if (closing && moving == 0) finishAndRemoveTask(); }); }

  private void heard(JSONObject o) {
    switch (o.optString("e")) {
      case "room":
        JSONArray l = o.optJSONArray("loads");
        for (int i = 0; l != null && i < l.length(); i++) {
          JSONObject one = l.optJSONObject(i);
          Coming c = one == null ? null : coming.get(one.optString("id"));
          if (c != null && one.optString("state").equals("Done")) arrivedWhole(one.optString("id"), c);
        }
        tell(o);
        break;
      case "arrived": { Coming c = coming.get(o.optString("id")); if (c != null) arrivedWhole(o.optString("id"), c); break; }
      case "alldone": closing = true; break; // "Close when everything has arrived": the app ends once the last copy is in Downloads
      case "failed": quit(); tell(o); break;
      case "link": link(o); break;
      default: tell(o);
    }
  }

  private final java.util.Set<Coming> tried = new java.util.HashSet<>();
  private void arrivedWhole(String id, Coming c) { if (tried.add(c)) give(id, c); } // a second try is the person's to start

  private void link(JSONObject o) {
    String link = o.isNull("link") ? null : o.optString("link");
    if (link == null) { say(R.string.link_not_yet); return; }
    if (o.optBoolean("share")) { pick(Intent.createChooser(new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link), null), 0); return; }
    ClipData d = ClipData.newPlainText("", link);
    PersistableBundle secret = new PersistableBundle();
    secret.putBoolean(Build.VERSION.SDK_INT >= 33 ? ClipDescription.EXTRA_IS_SENSITIVE : "android.content.extra.IS_SENSITIVE", true); // not shown on the screen, or kept by the keyboard
    d.getDescription().setExtras(secret);
    getSystemService(ClipboardManager.class).setPrimaryClip(d);
    tell(line("e", "copied", "name", o.optString("name")));
  }

  // ---- Coming, going ----

  @Override protected void onResume() {
    super.onResume();
    arrived();
    if (live) Keep.set(this, true);
  }

  @SuppressWarnings("deprecation")
  @Override public void onBackPressed() { back(); } // Android 12 and earlier

  private void back() {
    if (web == null || !page) { finish(); return; }
    web.evaluateJavascript("back()", dealt -> { if (!"true".equals(dealt)) finishAndRemoveTask(); });
  }

  @Override protected void onSaveInstanceState(Bundle state) { /* nothing is written anywhere */ }

  @Override protected void onDestroy() {
    quit();
    Keep.set(this, false);
    mover.execute(() -> { Files.wipe(files.in); Files.wipe(files.out); });
    mover.shutdown(); // what's being copied to Downloads is finished first, if Android gives it the time
    if (web != null) {
      page = false;
      if (web.getParent() != null) ((ViewGroup) web.getParent()).removeView(web);
      web.destroy();
      web = null;
    }
    super.onDestroy();
  }
}
