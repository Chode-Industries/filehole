package io.github.chode_industries.filehole;

import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.webkit.MimeTypeMap;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.FileVisitResult;
import java.nio.file.Path;
import java.nio.file.SimpleFileVisitor;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.List;
import java.util.Locale;

/**
 * Files on their way. The engine only gets the app's private folder, which no other app can read: what's being sent is copied
 * in first, and what arrived is copied out to Downloads once every piece is checked. Android allows that with no permission.
 */
final class Files {
  /** Told now and then how many bytes have gone. Answers false to stop. */
  interface Count { boolean on(long bytes); }
  static final class Stopped extends IOException {}

  private final Context context;
  private final ContentResolver resolver;
  final File in, out;

  Files(Context c) {
    context = c.getApplicationContext();
    resolver = context.getContentResolver();
    in = new File(context.getNoBackupFilesDir(), "in");
    out = new File(context.getNoBackupFilesDir(), "out");
  }

  /** Everything an earlier room left: private copies, and unfinished files in Downloads. */
  void sweep() {
    wipe(in);
    wipe(out);
    Uri all = MediaStore.Downloads.EXTERNAL_CONTENT_URI;
    String[] id = { MediaStore.MediaColumns._ID }, me = { context.getPackageName() };
    String where = MediaStore.MediaColumns.IS_PENDING + "=1 AND " + MediaStore.MediaColumns.OWNER_PACKAGE_NAME + "=?";
    try (Cursor c = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R ? resolver.query(all, id, pending(where, me), null) : resolver.query(MediaStore.setIncludePending(all), id, where, me, null)) {
      while (c != null && c.moveToNext()) resolver.delete(ContentUris.withAppendedId(all, c.getLong(0)), null, null);
    } catch (RuntimeException e) { /* storage not ready: next time */ }
  }

  private static Bundle pending(String where, String[] args) {
    Bundle b = new Bundle();
    b.putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE);
    b.putString(ContentResolver.QUERY_ARG_SQL_SELECTION, where);
    b.putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, args);
    return b;
  }

  static void wipe(File top) {
    if (top == null || !top.exists()) return;
    try {
      java.nio.file.Files.walkFileTree(top.toPath(), new SimpleFileVisitor<Path>() { // never follows links
        @Override public FileVisitResult visitFile(Path p, BasicFileAttributes a) { return gone(p); }
        @Override public FileVisitResult visitFileFailed(Path p, IOException e) { return FileVisitResult.CONTINUE; }
        @Override public FileVisitResult postVisitDirectory(Path p, IOException e) { return gone(p); }
      });
    } catch (IOException | RuntimeException e) { /* next time */ }
  }

  private static FileVisitResult gone(Path p) {
    try { java.nio.file.Files.deleteIfExists(p); } catch (IOException e) { /* next time */ }
    return FileVisitResult.CONTINUE;
  }

  long room() { File f = context.getNoBackupFilesDir(); return f == null ? 0 : f.getUsableSpace(); }

  // ---- In: what the person chose to send ----

  /** Copies chosen files into a new folder. */
  void take(List<Uri> chosen, File to, Count count) throws IOException {
    long[] done = { 0 };
    for (Uri u : chosen) take(u, free(to, called(u)), count, done);
  }

  /** Copies a chosen folder, with everything in it, into a new folder. */
  void takeFolder(Uri tree, File to, Count count) throws IOException {
    Uri top = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
    String name = "Files";
    try (Cursor c = resolver.query(top, new String[] { DocumentsContract.Document.COLUMN_DISPLAY_NAME }, null, null, null)) {
      if (c != null && c.moveToFirst() && c.getString(0) != null) name = c.getString(0);
    } catch (RuntimeException e) { /* then it's called Files */ }
    folder(tree, DocumentsContract.getTreeDocumentId(tree), free(to, safe(name)), count, new long[] { 0 }, 0);
  }

  private void folder(Uri tree, String id, File to, Count count, long[] done, int deep) throws IOException {
    if (deep > 40 || !to.mkdirs()) throw new IOException();
    String[] want = { DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE };
    try (Cursor c = resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id), want, null, null, null)) {
      if (c == null) throw new IOException();
      while (c.moveToNext()) {
        File f = free(to, safe(c.getString(1)));
        if (DocumentsContract.Document.MIME_TYPE_DIR.equals(c.getString(2))) folder(tree, c.getString(0), f, count, done, deep + 1);
        else take(DocumentsContract.buildDocumentUriUsingTree(tree, c.getString(0)), f, count, done);
      }
    } catch (RuntimeException e) { throw new IOException(e); }
  }

  private void take(Uri from, File to, Count count, long[] done) throws IOException {
    try (InputStream i = resolver.openInputStream(from); OutputStream o = new FileOutputStream(to)) {
      if (i == null) throw new IOException();
      copy(i, o, count, done);
    } catch (RuntimeException e) { throw new IOException(e); } // the other app said no
  }

  private static void copy(InputStream i, OutputStream o, Count count, long[] done) throws IOException {
    byte[] b = new byte[1 << 18];
    for (int n; (n = i.read(b)) > 0; ) {
      o.write(b, 0, n);
      done[0] += n;
      if (!count.on(done[0])) throw new Stopped();
    }
  }

  private String called(Uri u) {
    try (Cursor c = resolver.query(u, new String[] { OpenableColumns.DISPLAY_NAME }, null, null, null)) {
      if (c != null && c.moveToFirst()) return safe(c.getString(0));
    } catch (RuntimeException e) { /* then it's called file */ }
    return "file";
  }

  /** One part of a path and never more, whatever the other app calls it. */
  static String safe(String name) {
    if (name == null) return "file";
    String s = name.replaceAll("[/\\\\\\x00-\\x1f\\x7f]", "_").trim();
    while (s.getBytes(java.nio.charset.StandardCharsets.UTF_8).length > 200) s = s.substring(0, s.offsetByCodePoints(s.length(), -1));
    return s.isEmpty() || s.equals(".") || s.equals("..") ? "file" : s;
  }

  private static File free(File in, String name) {
    File f = new File(in, name);
    int dot = name.lastIndexOf('.');
    for (int n = 1; f.exists(); n++) f = new File(in, dot > 0 ? name.substring(0, dot) + " (" + n + ")" + name.substring(dot) : name + " (" + n + ")");
    return f;
  }

  // ---- Out: what arrived ----

  /** Copies everything in a folder to Downloads. All of it, or none. */
  void give(File from) throws IOException {
    java.util.ArrayList<Uri> made = new java.util.ArrayList<>();
    try {
      give(from, "", made);
      ContentValues v = new ContentValues();
      v.put(MediaStore.MediaColumns.IS_PENDING, 0);
      for (Uri u : made) if (resolver.update(u, v, null, null) != 1) throw new IOException();
    } catch (IOException | RuntimeException e) {
      for (Uri u : made) try { resolver.delete(u, null, null); } catch (RuntimeException x) { /* sweep gets it */ }
      throw e instanceof IOException ? (IOException) e : new IOException(e);
    }
  }

  private void give(File from, String path, List<Uri> made) throws IOException {
    File[] all = from.listFiles();
    if (all == null) throw new IOException();
    for (File f : all) {
      if (java.nio.file.Files.isSymbolicLink(f.toPath())) continue; // the engine makes none
      if (f.isDirectory()) { give(f, path + "/" + f.getName(), made); continue; }
      ContentValues v = new ContentValues();
      v.put(MediaStore.MediaColumns.DISPLAY_NAME, f.getName());
      v.put(MediaStore.MediaColumns.MIME_TYPE, type(f.getName()));
      v.put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + path);
      v.put(MediaStore.MediaColumns.IS_PENDING, 1); // hidden from other apps until it's finished
      Uri u = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v);
      if (u == null) throw new IOException();
      made.add(u);
      try (InputStream i = new FileInputStream(f); OutputStream o = resolver.openOutputStream(u)) {
        if (o == null) throw new IOException();
        copy(i, o, n -> true, new long[] { 0 });
      }
    }
  }

  // The type Android itself gives this ending. Any other makes it add an ending of its own.
  private static String type(String name) {
    int dot = name.lastIndexOf('.');
    String t = dot < 0 ? null : MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substring(dot + 1).toLowerCase(Locale.ROOT));
    return t == null ? "application/octet-stream" : t;
  }

  static long[] measure(File f) { // bytes, files
    File[] in = f.listFiles();
    if (in == null) return new long[] { f.length(), 1 };
    long[] all = { 0, 0 };
    for (File g : in) { long[] m = measure(g); all[0] += m[0]; all[1] += m[1]; }
    return all;
  }
}
