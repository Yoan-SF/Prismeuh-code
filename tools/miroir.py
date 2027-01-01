#!/usr/bin/env python3
"""Faux Mojang / NeoForge / Fabric / Modrinth / Microsoft pour tester Prismeuh hors ligne.
usage: miroir.py PORT   puis PRISME_MIROIR=http://127.0.0.1:PORT (build avec --features miroir)"""
import hashlib, http.server, io, json, os, subprocess, sys, tempfile, time, urllib.parse as U, zipfile
PORT = int(sys.argv[1]); F = {}; HITS = {}
sha = lambda b: hashlib.sha1(b).hexdigest()
def put(path, data):
    data = data if isinstance(data, bytes) else (json.dumps(data) if not isinstance(data, str) else data).encode()
    F[path] = data; return {'url': 'https://' + path, 'sha1': sha(data), 'size': len(data)}
def jar(files, main=None):
    b = io.BytesIO()
    with zipfile.ZipFile(b, 'w') as z:
        if main: z.writestr('META-INF/MANIFEST.MF', f'Manifest-Version: 1.0\r\nMain-Class: {main}\r\n')
        for k, v in files.items(): z.writestr(k, v)
    return b.getvalue()
tmp = tempfile.mkdtemp()
open(tmp + '/Game.java', 'w').write('''import java.nio.file.*; public class Game { public static void main(String[] a) throws Exception {
 Files.createDirectories(Path.of("logs")); StringBuilder s = new StringBuilder("[12:00:00] [main/INFO]: Faux Minecraft\\n");
 s.append("cp=").append(System.getProperty("java.class.path")).append("\\nxmx=").append(Runtime.getRuntime().maxMemory() >> 20).append("\\n");
 for (String x : a) s.append(x).append(" "); Files.writeString(Path.of("logs/latest.log"), s + "\\n"); 
 for (String p : System.getProperty("java.class.path").split(java.io.File.pathSeparator)) if (!Files.exists(Path.of(p))) throw new Error("absent " + p);
 if (System.getenv("DEMO_FAIL") != null) throw new Error("boum"); Thread.sleep(Long.parseLong(System.getenv().getOrDefault("DEMO_MS", "9000"))); } }''')
open(tmp + '/Inst.java', 'w').write('''import java.nio.file.*; public class Inst { public static void main(String[] a) throws Exception {
 if (!a[0].equals("--installClient")) System.exit(2); Path r = Path.of(a[1]); if (!Files.exists(r.resolve("launcher_profiles.json"))) System.exit(3); Thread.sleep(1500);
 try (var i = Inst.class.getResourceAsStream("/version.json")) { byte[] b = i.readAllBytes(); Path d = r.resolve("versions/neoforge-21.1.200"); Files.createDirectories(d); Files.write(d.resolve("neoforge-21.1.200.json"), b); }
 Path l = r.resolve("libraries/net/neoforged/fabrique/1/fabrique-1.jar"); Files.createDirectories(l.getParent()); try (var z = new java.util.zip.ZipOutputStream(Files.newOutputStream(l))) { z.putNextEntry(new java.util.zip.ZipEntry("x")); } } }''')
subprocess.run(['javac', '-d', tmp, tmp + '/Game.java', tmp + '/Inst.java'], check=True, stderr=subprocess.DEVNULL)
cls = lambda n: open(f'{tmp}/{n}.class', 'rb').read()
P = 'piston-meta.mojang.com/'
lib = lambda n, x: {'name': n, 'downloads': {'artifact': dict(put('libraries.minecraft.net/' + x, jar({'v.txt': n, 'pad': 'x' * 3_000_00})), path=x)}}
idx = {'objects': {f'son/{k}.ogg': {'hash': (h := sha(d := os.urandom(2000 + k))), 'size': len(d), '_': put(f'resources.download.minecraft.net/{h[:2]}/{h}', d) and 0} for k in range(400)}}
rule = lambda f: [{'action': 'allow', 'features': {f: True}}]
def vanilla(v, comp):
    j = {'id': v, 'type': 'release', 'mainClass': 'Game', 'assets': '17', 'javaVersion': {'component': comp, 'majorVersion': 21},
      'assetIndex': dict(put(P + 'v1/packages/i/17.json', idx), id='17'), 'downloads': {'client': put(P + f'client/{v}.jar', jar({'Game.class': cls('Game'), 'v': v}))},
      'logging': {'client': {'argument': '-Dlog4j.configurationFile=${path}', 'file': dict(put(P + 'log/client.xml', '<x/>'), id='client.xml')}},
      'libraries': [lib('org.ow2.asm:asm:9.3', 'org/ow2/asm/asm/9.3/asm-9.3.jar'), lib('com.mojang:brigadier:1', 'com/mojang/brigadier/1/brigadier-1.jar'),
        dict(lib('ca.weblite:java-objc-bridge:1', 'ca/x/1/x-1.jar'), rules=[{'action': 'allow', 'os': {'name': 'osx'}}])],
      'arguments': {'jvm': ['-Djava.library.path=${natives_directory}', '-cp', '${classpath}'], 'game': ['--username', '${auth_player_name}', '--uuid', '${auth_uuid}', '--accessToken', '${auth_access_token}', '--version', '${version_name}', '--gameDir', '${game_directory}', '--assetsDir', '${assets_root}', '--assetIndex', '${assets_index_name}',
        {'rules': rule('is_demo_user'), 'value': '--demo'}, {'rules': rule('is_quick_play_singleplayer'), 'value': ['--quickPlaySingleplayer', '${quickPlaySingleplayer}']}]}}
    return dict(put(P + f'v1/packages/x/{v}.json', j), id=v, type='release')
VS = [vanilla('26.4.1', 'java-runtime-delta'), {'id': '26.5-snapshot-1', 'type': 'snapshot', 'url': '', 'sha1': ''}, vanilla('1.21.1', 'java-runtime-delta'), vanilla('1.20.1', 'java-runtime-delta')]
put(P + 'mc/game/version_manifest_v2.json', {'latest': {}, 'versions': VS + [{'id': f'1.{k}', 'type': 'release', 'url': '', 'sha1': ''} for k in range(19, 6, -1)]})
def runtime(plat, files): return [{'manifest': put(P + f'jre/{plat}.json', {'files': dict({'bin': {'type': 'directory'}}, **{k: {'type': 'file', 'executable': True, 'downloads': {'raw': put(P + f'jre/{plat}/{k}', d)}} for k, d in files.items()})}), 'version': {'name': '21.0.13'}}]
win = os.environ.get('WINJAVA'); wj = open(win, 'rb').read() if win else b'x'
put(P + 'v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json', {'linux': {'java-runtime-delta': runtime('linux', {'bin/java': '#!/bin/sh\nexec java "$@"\n', 'lib/modules': 'm' * 8_000_000})}, 'windows-x64': {'java-runtime-delta': runtime('windows-x64', {'bin/java.exe': wj, 'bin/javaw.exe': wj})}})
nv = {'id': 'neoforge-21.1.200', 'inheritsFrom': '1.21.1', 'type': 'release', 'mainClass': 'Game', 'libraries': [lib('org.ow2.asm:asm:9.8', 'org/ow2/asm/asm/9.8/asm-9.8.jar'), {'name': 'net.neoforged:fabrique:1', 'downloads': {'artifact': {'path': 'net/neoforged/fabrique/1/fabrique-1.jar', 'url': '', 'sha1': '', 'size': 0}}}], 'arguments': {'jvm': ['-DlibraryDirectory=${library_directory}', '-DignoreList=${version_name}.jar'], 'game': ['--fml.neoForgeVersion', '21.1.200']}}
i = jar({'Inst.class': cls('Inst'), 'version.json': json.dumps(nv), 'install_profile.json': json.dumps({'json': '/version.json', 'processors': [{}]})}, 'Inst')
b = 'maven.neoforged.net/releases/net/neoforged/neoforge/21.1.200/neoforge-21.1.200-installer.jar'; put(b, i); put(b + '.sha1', sha(i))
put('maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge', {'versions': ['21.1.9', '21.1.200', '21.1.201-beta', '26.4.1.9-beta']})
put('meta.fabricmc.net/v2/versions/loader/26.4.1', [{'loader': {'version': '0.20.1', 'stable': True}}])
fl = put('maven.fabricmc.net/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar', jar({'f': 'x'}))
put('meta.fabricmc.net/v2/versions/loader/26.4.1/0.20.1/profile/json', {'id': 'fabric', 'inheritsFrom': '26.4.1', 'type': 'release', 'mainClass': 'Game', 'libraries': [{'name': 'net.fabricmc:fabric-loader:0.20.1', 'url': 'https://maven.fabricmc.net/'}], 'arguments': {'jvm': [], 'game': []}})
# Modrinth
def png(n):
    from PIL import Image
    b = io.BytesIO(); h = hashlib.md5(n.encode()).digest(); im = Image.new('RGB', (8, 8), tuple(h[:3])); [im.putpixel((x, y), tuple(h[3:6])) for x in range(8) for y in range(8) if h[(x * 5 + y) % 16] > 120]; im.resize((96, 96), 0).save(b, 'WEBP'); return b.getvalue()
MODS = [('sodium', 'Sodium', 'Moteur de rendu bien plus rapide', 272412627, ['fapi']), ('fapi', 'Architectury API', 'Bibliothèque pour mods multi-loaders', 98000000, []), ('ae2', 'Applied Energistics 2', 'Stockage et autocraft en réseau', 61000000, ['fapi', 'guide']), ('guide', 'GuideME', 'Guides en jeu', 9000000, []), ('jade', 'Jade', 'Affiche ce que tu regardes', 88000000, []), ('mek', 'Mekanism', 'Machines, énergie et gaz', 43000000, [])]
PACKS = [('fo', 'Fabulously Optimized', 'Performances et confort, sans changer le jeu', 31000000), ('cob', 'Cobblemon Official', 'Des créatures à attraper dans un monde cubique', 24000000), ('bmc', 'Better MC', 'Une grande aventure avec boss et donjons', 9800000), ('pry', 'Prominence II', 'Un RPG fantastique complet', 5100000)]
VER = {}
def ver(pid, name, data, deps=()):
    f = put(f'cdn.modrinth.com/data/{pid}/{name}', data)
    return {'id': 'v' + pid, 'project_id': pid, 'version_type': 'release', 'date_published': '2026-12-01T00:00:00Z', 'dependencies': [{'project_id': d, 'dependency_type': 'required'} for d in deps], 'files': [{'primary': True, 'url': f['url'], 'filename': name, 'size': f['size'], 'hashes': {'sha1': f['sha1']}}]}
for pid, t, a, d, deps in MODS:
    VER[pid] = ver(pid, pid + '-1.0.jar', jar({'META-INF/neoforge.mods.toml': f'[[mods]]\nmodId="{pid}"\nversion="1.0"\ndisplayName="{t}"\ndescription="{a}"\n', 'pad': os.urandom(200000)}), deps)
for pid, t, a, d in PACKS:
    m = [put(f'cdn.modrinth.com/data/m{pid}{k}/m{k}.jar', jar({'pad': os.urandom(400000)})) for k in range(12)]
    ix = {'formatVersion': 1, 'game': 'minecraft', 'name': t, 'dependencies': {'minecraft': '1.21.1', 'neoforge': '21.1.200'}, 'files': [{'path': f'mods/m{k}.jar', 'downloads': [x['url']], 'fileSize': x['size'], 'hashes': {'sha1': x['sha1']}, 'env': {'client': 'required' if k else 'unsupported'}} for k, x in enumerate(m)]}
    VER[pid] = ver(pid, pid + '.mrpack', jar({'modrinth.index.json': json.dumps(ix), 'overrides/config/a.toml': 'a=1', 'client-overrides/options.txt': 'lang:fr_fr'}))
for x in MODS + PACKS: put(f'cdn.modrinth.com/icon/{x[0]}.webp', png(x[1]))
# anciennes versions, pour les mises à jour
OLD = {}
for pid in ('jade', 'mek'):
    v = ver(pid, pid + '-0.9.jar', jar({'META-INF/neoforge.mods.toml': f'[[mods]]\nmodId="{pid}"\nversion="0.9"\ndisplayName="{dict((m[0], m[1]) for m in MODS)[pid]}"\n'})); v['date_published'] = '2026-01-01T00:00:00Z'; OLD[pid] = v
VER['tex'] = ver('tex', 'Faithful 64x.zip', jar({'pack.mcmeta': json.dumps({'pack': {'pack_format': 34, 'description': '§aTextures fidèles, en plus fin'}}), 'pack.png': png('tex')}))
VER['sh'] = ver('sh', 'Complementary.zip', jar({'shaders/x': 'x'}))
# CurseForge
def murmur(d):
    d = bytes(b for b in d if b not in (9, 10, 13, 32)); M = 0x5bd1e995; h = 1 ^ len(d); n = len(d) // 4 * 4
    for i in range(0, n, 4):
        k = int.from_bytes(d[i:i+4], 'little') * M & 0xffffffff; k ^= k >> 24; h = (h * M & 0xffffffff) ^ (k * M & 0xffffffff)
    if len(d) > n: h = (h ^ int.from_bytes(d[n:], 'little')) * M & 0xffffffff
    h ^= h >> 13; h = h * M & 0xffffffff; return h ^ h >> 15
CF, CM = {}, {}
def cmod(mid, name, about, cls, dl, files, deps=(), lock=False):
    CM[mid] = {'id': mid, 'name': name, 'summary': about, 'classId': cls, 'downloadCount': dl, 'logo': {'thumbnailUrl': put(f'media.forgecdn.net/{mid}.png', png(name))['url']}, 'links': {'websiteUrl': f'https://www.curseforge.com/minecraft/mc-mods/m{mid}'},
      'latestFilesIndexes': [{'gameVersion': '1.21.1', 'fileId': f, 'filename': n, 'releaseType': 1, 'modLoader': 6} for f, n, _ in files]}
    for f, n, data in files:
        x = put(f'edge.forgecdn.net/files/{f}/{n}', data)
        CF[f] = {'id': f, 'modId': mid, 'fileName': n, 'fileLength': len(data), 'fileDate': f'2026-0{f % 9 + 1}-01T00:00:00Z', 'releaseType': 1, 'downloadUrl': None if lock else x['url'], 'hashes': [{'value': x['sha1'], 'algo': 1}, {'value': 'x', 'algo': 2}], 'fileFingerprint': murmur(data), 'dependencies': [{'modId': d, 'relationType': 3} for d in deps]}
tj = lambda n, v: jar({'META-INF/neoforge.mods.toml': f'[[mods]]\nmodId="x"\nversion="{v}"\ndisplayName="{n}"\n', 'p': os.urandom(90000)})
cmod(101, 'Ender IO', 'Conduits et machines compactes', 6, 190_000_000, [(1001, 'enderio-7.0.jar', tj('Ender IO', '7.0')), (1003, 'enderio-7.1.jar', tj('Ender IO', '7.1'))], [102])
cmod(102, 'Grappler', 'Bibliothèque de conduits', 6, 12_000_000, [(1012, 'grappler-1.jar', tj('Grappler', '1'))])
cmod(103, 'RFTools Base', 'La base commune des RFTools', 6, 95_000_000, [(1021, 'rftoolsbase-5.jar', tj('RFTools Base', '5'))], lock=True)
cmod(104, 'Textures du pack', 'Un pack de textures', 12, 1000, [(1031, 'textures.zip', jar({'pack.mcmeta': '{}'}))])
cmod(900, 'FTB OceanBlock 2', 'Un océan, un conduit, et beaucoup de machines', 4471, 3_400_000, [(9001, 'oceanblock2.zip', jar({'manifest.json': json.dumps({'manifestType': 'minecraftModpack', 'manifestVersion': 1, 'name': 'FTB OceanBlock 2', 'overrides': 'overrides', 'minecraft': {'version': '1.21.1', 'modLoaders': [{'id': 'neoforge-21.1.200', 'primary': True}]}, 'files': [{'projectID': CF[f]['modId'], 'fileID': f} for f in (1003, 1012, 1021, 1031)]}), 'overrides/config/x.toml': 'a=1', 'overrides/kubejs/a.js': '//'}))])
open('/tmp/reserve.jar', 'wb').write(F['edge.forgecdn.net/files/1021/rftoolsbase-5.jar'])
for n in ('jade', 'mek'): open(f'/tmp/old-{n}.jar', 'wb').write(F[f'cdn.modrinth.com/data/{n}/{n}-0.9.jar'])
open('/tmp/old-enderio.jar', 'wb').write(F['edge.forgecdn.net/files/1001/enderio-7.0.jar'])
CID = '11111111-2222-3333-4444-555555555555'; polls = [0]
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def out(self, d, c=200):
        d = d if isinstance(d, bytes) else json.dumps(d).encode()
        self.send_response(c); self.send_header('Content-Length', str(len(d))); self.end_headers(); self.wfile.write(d)
    def do_GET(self):
        p, _, q = self.path[1:].partition('?'); q = U.parse_qs(q); HITS[p] = HITS.get(p, 0) + 1; p = U.unquote(p)
        if p == '_hits': return self.out(HITS)
        if p in F: time.sleep(0.004); return self.out(F[p])
        if p == 'api.modrinth.com/v2/search':
            facets = q['facets'][0]; s = PACKS if 'modpack' in facets else [('tex', 'Faithful 64x', 'Textures fidèles', 9_000_000, [])] if 'resourcepack' in facets else [('sh', 'Complementary', 'Shaders', 50_000_000, [])] if 'project_type:shader' in facets else MODS; w = q.get('query', [''])[0].lower()
            return self.out({'hits': [{'project_id': x[0], 'title': x[1], 'description': x[2], 'downloads': x[3], 'icon_url': f'https://cdn.modrinth.com/icon/{x[0]}.webp'} for x in s if w in x[1].lower()]})
        s = p.split('/')
        if p.startswith('api.modrinth.com/v2/project/') and s[-1] == 'version': return self.out([VER[s[3]]] if s[3] in VER else [])
        if p.startswith('api.curseforge.com/'):
            if self.headers.get('x-api-key') != 'TESTKEY': return self.out({}, 403)
            if p.endswith('mods/search'): return self.out({'data': [m for m in CM.values() if str(m['classId']) == q['classId'][0] and q.get('searchFilter', [''])[0].lower() in m['name'].lower()]})
            if s[-1] == 'files': return self.out({'data': [f for f in CF.values() if str(f['modId']) == s[3]]})
        if p.endswith('minecraft/profile'): return self.out({'id': 'abcdef', 'name': 'Yoan'}) if 'MCTOKEN' in self.headers.get('Authorization', '') else self.out({}, 401)
        self.out({}, 404)
    def do_POST(self):
        b = self.rfile.read(int(self.headers.get('Content-Length') or 0)).decode(); p = self.path[1:]; f = U.parse_qs(b)
        if p.endswith('devicecode'): return self.out({'user_code': 'ABCD-WXYZ', 'device_code': 'D', 'verification_uri': 'https://www.microsoft.com/link', 'interval': 1, 'expires_in': 900}) if f['client_id'] == [CID] else self.out({'error': 'unauthorized_client'}, 400)
        if p.endswith('/token'):
            polls[0] += 1
            return self.out({'error': 'authorization_pending'}, 400) if polls[0] < 5 else self.out({'access_token': 'A', 'refresh_token': 'SECRETREFRESH'})
        if 'user/authenticate' in p: return self.out({'Token': 'X'})
        if 'xsts' in p: return self.out({'Token': 'Y', 'DisplayClaims': {'xui': [{'uhs': 'u'}]}})
        if 'login_with_xbox' in p: return self.out({'access_token': 'MCTOKEN'} if json.loads(b)['identityToken'] == 'XBL3.0 x=u;Y' else {})
        sh = lambda v: v['files'][0]['hashes']['sha1']
        if p.endswith('version_files'):
            hs = json.loads(b)['hashes']; return self.out({sh(v): v for v in [*VER.values(), *OLD.values()] if sh(v) in hs})
        if p.endswith('version_files/update'):
            hs = json.loads(b)['hashes']; return self.out({sh(v): VER[v['project_id']] for v in [*VER.values(), *OLD.values()] if sh(v) in hs})
        if p.startswith('api.curseforge.com/'):
            if self.headers.get('x-api-key') != 'TESTKEY': return self.out({}, 403)
            j = json.loads(b)
            if p.endswith('mods/files'): return self.out({'data': [CF[i] for i in j['fileIds'] if i in CF]})
            if p.endswith('v1/mods'): return self.out({'data': [CM[i] for i in j['modIds'] if i in CM]})
            if 'fingerprints' in p: return self.out({'data': {'exactMatches': [{'id': f['modId'], 'file': f} for f in CF.values() if f['fileFingerprint'] in j['fingerprints']]}})
        self.out({}, 404)
print('prêt', len(F), flush=True); http.server.ThreadingHTTPServer(('127.0.0.1', PORT), H).serve_forever()
