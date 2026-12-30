"""Last look at the finished apk: what it may do, what's reachable from outside, and that nothing slipped in. Usage: inspect_apk.py aapt2 apk"""
import re, struct, subprocess, sys, zipfile
aapt2, apk = sys.argv[1:]
run = lambda *a: subprocess.run([aapt2, 'dump', *a], check=True, capture_output=True, text=True).stdout
badging, tree = run('badging', apk), run('xmltree', '--file', 'AndroidManifest.xml', apk)
def same(what, got, want):
    if got != want: sys.exit(f'{what}: {got} instead of {want}')
P, C = 'android.permission.', 'io.github.chode_industries.filehole'
same('permissions', set(re.findall(r"^uses-permission: name='([^']+)'", badging, re.M)), {P + p for p in ('INTERNET', 'FOREGROUND_SERVICE', 'FOREGROUND_SERVICE_DATA_SYNC', 'POST_NOTIFICATIONS', 'WAKE_LOCK')})
same('package', re.search(r"package: name='([^']+)'", badging)[1], C)
same('versions', (re.search(r"^(?:minSdkVersion|sdkVersion):'(\d+)'", badging, re.M)[1], re.search(r"targetSdkVersion:'(\d+)'", badging)[1]), ('29', '36'))
same('debuggable', 'debuggable' in tree, False)
parts, kind, name = {}, '', None
for l in tree.splitlines():
    if m := re.match(r'\s*E: (\w+)', l): kind, name = m[1], None
    elif kind in ('activity', 'service', 'receiver', 'provider'):
        if m := re.search(r'android:name\(0x\w+\)="([^"]+)"', l): name = C + m[1] if m[1][0] == '.' else m[1]; parts[name] = False
        elif m := re.search(r'android:exported\(0x\w+\)=(\w+)', l): parts[name] = m[1] == 'true'
same('reachable parts', parts, {C + '.Main': True, C + '.Arrive': True, C + '.Keep': False})
same('unencrypted addresses', len(re.findall(r'cleartextTrafficPermitted[^\n]*=true', run('xmltree', '--file', 'res/xml/network.xml', apk))), 0)
with zipfile.ZipFile(apk) as z:
    same('broken entry', z.testzip(), None)
    names = z.namelist(); same('repeated names', len(names), len(set(names)))
    same('unexpected files', [n for n in names if not re.fullmatch(r'AndroidManifest\.xml|classes\.dex|resources\.arsc|res/[\w./-]+\.xml|assets/index\.html|lib/arm64-v8a/libhole\.so', n)], [])
    raw = open(apk, 'rb').read()
    for i in z.infolist():
        if i.compress_type == 0:
            n, e = struct.unpack('<HH', raw[i.header_offset + 26:i.header_offset + 30])
            same(f'alignment of {i.filename}', (i.header_offset + 30 + n + e) % 4, 0)
    same('resources.arsc stored', z.getinfo('resources.arsc').compress_type, 0)
    dex, engine = z.read('classes.dex'), z.read('lib/arm64-v8a/libhole.so')
    for word in (b'/home/', b'/root/', b'/tmp/'): same(f'{word} in the code', word in dex, False)
    same('the engine is a program for arm64', (engine[:4], engine[4], struct.unpack('<HH', engine[16:20])[1]), (b'\x7fELF', 2, 183))
    off, size, count = struct.unpack('<Q', engine[32:40])[0], *struct.unpack('<HH', engine[54:58])
    for k in range(count):
        kind_, align = struct.unpack('<I', engine[off + k * size:off + k * size + 4])[0], struct.unpack('<Q', engine[off + k * size + 48:off + k * size + 56])[0]
        same('needs a loader', kind_ == 3, False)
        if kind_ == 1: same('fits phones with 16 KB pages', align >= 16384, True)
print(f'{len(names)} files, 5 permissions, reachable from outside: Main and Arrive')
