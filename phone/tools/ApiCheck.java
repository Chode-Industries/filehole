import java.io.DataInputStream;
import java.io.File;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;
import java.util.regex.*;

/**
 * Stands in for lint's API checks. Reads every Android and Java call in the compiled classes and looks it up in Android's
 * own lists of public API: all must be in the newest list, and whatever isn't in Android 8's must be named in newer.txt,
 * which says where the version check is. Runs with those classes and Android's on its class path. Usage: ApiCheck new.txt[,more.txt] old.txt newer.txt classes-dir
 */
public class ApiCheck {
  record Type(String parent, List<String> faces, Set<String> members) {}

  public static void main(String[] a) throws Exception {
    Map<String, Type> now = read(a[0]), then = read(a[1]);
    Set<String> known = new TreeSet<>();
    for (String l : Files.readAllLines(Path.of(a[2]))) if (!l.isBlank() && !l.startsWith("#")) known.add(l.split("\\s+")[0]);
    Set<String> used = new TreeSet<>();
    try (var s = Files.walk(Path.of(a[3]))) { for (Path p : (Iterable<Path>) s.filter(p -> p.toString().endsWith(".class"))::iterator) refs(p.toFile(), used); }
    int bad = 0, n = 0;
    Set<String> newer = new TreeSet<>();
    for (String u : used) {
      String type = u.contains("#") ? u.substring(0, u.indexOf('#')) : u, member = u.contains("#") ? u.substring(u.indexOf('#') + 1) : null;
      if (type.startsWith("io.github.chode_industries.")) { if (member == null || (type = inherited(a[3], type, member)) == null) continue; u = type + "#" + member; }
      if (!type.startsWith("android.") && !type.startsWith("java.") || type.startsWith("java.lang.invoke.")) continue;
      n++;
      if (!has(now, type, member)) { System.err.println("not public API: " + u); bad++; } else if (!has(then, type, member)) newer.add(u);
    }
    for (String u : newer) if (!known.contains(u)) { System.err.println("newer than Android 10 and not in newer.txt: " + u); bad++; }
    for (String k : known) if (!newer.contains(k)) { System.err.println("in newer.txt but not used: " + k); bad++; }
    if (bad > 0) System.exit(1);
    System.out.println(n + " uses of Android and Java checked, " + newer.size() + " newer than Android 8, all behind a version check");
  }

  // A method called on one of our own classes: null if it's ours, otherwise the Android class it comes from.
  static String inherited(String classes, String type, String member) throws Exception {
    String file = type.replace('.', '/');
    while (!new File(classes, file + ".class").exists()) { int i = file.lastIndexOf('/'); file = file.substring(0, i) + "$" + file.substring(i + 1); }
    Class<?> c = Class.forName(file.replace('/', '.'), false, ApiCheck.class.getClassLoader());
    String name = member.split("/")[0];
    for (; c.getName().startsWith("io.github.chode_industries."); c = c.getSuperclass()) {
      if (name.equals("<init>")) return null;
      if (c.isInterface()) return null;
      for (var m : c.getDeclaredMethods()) if ((m.getName() + "/" + m.getParameterCount()).equals(member)) return null;
      for (var f : c.getDeclaredFields()) if (f.getName().equals(member)) return null;
    }
    return c.getCanonicalName();
  }

  static boolean has(Map<String, Type> api, String type, String member) {
    Type t = api.get(type);
    if (t == null) return false;
    if (member == null || t.members.contains(member)) return true;
    if (member.startsWith("<init>")) return false;
    if (t.parent != null && has(api, t.parent, member)) return true;
    for (String f : t.faces) if (has(api, f, member)) return true;
    return !type.equals("java.lang.Object") && has(api, "java.lang.Object", member);
  }

  // The signature files: packages, types, and one member on each line.
  static Map<String, Type> read(String files) throws Exception {
    Map<String, Type> out = new HashMap<>();
    for (String f : files.split(",")) read(f, out);
    return out;
  }

  static void read(String file, Map<String, Type> out) throws Exception {
    String pack = "";
    Type t = null;
    String name = "";
    Pattern head = Pattern.compile("\\b(class|interface|enum|@interface) ([\\w.]+)(.*)\\{");
    for (String l : Files.readAllLines(Path.of(file))) {
      l = l.replaceAll("@[\\w.]+\\((?:[^()\"]++|\"[^\"]*+\"|\\([^()]*+\\))*+\\) ?", "").strip();
      if (l.startsWith("package ")) { pack = l.replaceAll("package (?:@\\w+ )*([\\w.]+) \\{", "$1"); continue; }
      if (l.startsWith("method ") || l.startsWith("ctor ")) {
        int open = l.indexOf('('), close = l.lastIndexOf(')');
        String m = l.startsWith("ctor") ? "<init>" : l.substring(l.lastIndexOf(' ', open) + 1, open);
        t.members.add(m + "/" + count(l.substring(open + 1, close)));
      } else if (l.startsWith("field ") || l.startsWith("enum_constant ")) {
        String f = l.replaceAll("( =.*)?;.*$", "");
        t.members.add(f.substring(f.lastIndexOf(' ') + 1));
      } else {
        Matcher m = head.matcher(l);
        if (!m.find()) continue;
        name = pack + "." + m.group(2);
        String rest = m.group(3), flat;
        do { flat = rest; rest = rest.replaceAll("<[^<>]*>", ""); } while (!flat.equals(rest));
        Matcher ext = Pattern.compile("extends ([\\w. ]+?)(?= implements|$)").matcher(rest.strip()), imp = Pattern.compile("implements ([\\w. ]+)").matcher(rest.strip());
        List<String> faces = new ArrayList<>();
        String parent = m.group(1).equals("enum") ? "java.lang.Enum" : "java.lang.Object";
        if (ext.find()) { String[] e = ext.group(1).strip().split(" "); if (m.group(1).equals("interface")) faces.addAll(full(e)); else parent = full(e).get(0); }
        if (imp.find()) faces.addAll(full(imp.group(1).strip().split(" ")));
        Type had = out.get(name);
        if (had != null) { t = had; continue; } // in two lists: both count
        t = new Type(name.equals("java.lang.Object") ? null : parent, faces, new HashSet<>());
        out.put(name, t);
      }
    }
  }

  static List<String> full(String[] names) { // java.lang is left out in the newer files
    List<String> out = new ArrayList<>();
    for (String n : names) if (!n.isBlank()) out.add(n.contains(".") && Character.isLowerCase(n.charAt(0)) ? n : "java.lang." + n);
    return out;
  }

  static int count(String args) {
    if (args.isBlank()) return 0;
    int depth = 0, n = 1;
    for (char c : args.toCharArray()) { if (c == '<' || c == '(') depth++; else if (c == '>' || c == ')') depth--; else if (c == ',' && depth == 0) n++; }
    return n;
  }

  // Every class, method and field a class file mentions, from its constant pool.
  static void refs(File f, Set<String> out) throws Exception {
    try (DataInputStream in = new DataInputStream(new java.io.BufferedInputStream(new java.io.FileInputStream(f)))) {
      in.readLong();
      int n = in.readUnsignedShort();
      Object[] pool = new Object[n];
      for (int i = 1; i < n; i++) {
        int tag = in.readUnsignedByte();
        switch (tag) {
          case 1 -> pool[i] = in.readUTF();
          case 3, 4 -> in.readInt();
          case 5, 6 -> { in.readLong(); i++; }
          case 7, 8, 16, 19, 20 -> pool[i] = new int[] { tag, in.readUnsignedShort() };
          case 9, 10, 11, 12, 17, 18 -> pool[i] = new int[] { tag, in.readUnsignedShort(), in.readUnsignedShort() };
          case 15 -> { in.readByte(); in.readShort(); }
          default -> throw new Exception("class file");
        }
      }
      for (Object o : pool) {
        if (!(o instanceof int[] r)) continue;
        if (r[0] == 7) { String c = (String) pool[r[1]]; if (!c.startsWith("[")) out.add(c.replace('/', '.').replace('$', '.')); }
        if (r[0] < 9 || r[0] > 11) continue;
        String c = ((String) pool[((int[]) pool[r[1]])[1]]);
        if (c.startsWith("[")) continue;
        int[] nt = (int[]) pool[r[2]];
        String name = (String) pool[nt[1]], desc = (String) pool[nt[2]];
        out.add(c.replace('/', '.').replace('$', '.') + "#" + name + (desc.startsWith("(") ? "/" + args(desc) : ""));
      }
    }
  }

  static int args(String d) {
    int n = 0;
    for (int i = 1; d.charAt(i) != ')'; i++, n++) { while (d.charAt(i) == '[') i++; if (d.charAt(i) == 'L') i = d.indexOf(';', i); }
    return n;
  }
}
