#!/usr/bin/env python3
"""Fabrique un faux dossier Prism pour tester Prismeuh sans Minecraft.
usage: demo.py DOSSIER [dossier de PNG pour les captures]"""
import gzip, io, json, os, random, shutil, stat, struct, sys, time, zipfile, zlib
root = sys.argv[1]; pics = sys.argv[2] if len(sys.argv) > 2 else None
random.seed(4); now = int(time.time() * 1000); H = 3600_000
def png(c, n=16):
    def ch(t, d): return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    rows = b''.join(b'\0' + b''.join(bytes(max(0, min(255, v + ((x*7+y*13) % 5) * 9 - (30 if x in (0, n-1) or y in (0, n-1) else 0))) for v in c) for x in range(n)) for y in range(n))
    return b'\x89PNG\r\n\x1a\n' + ch(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 2, 0, 0, 0)) + ch(b'IDAT', zlib.compress(rows)) + ch(b'IEND', b'')
def s(x): b = x.encode(); return struct.pack('>H', len(b)) + b
def level(name, last, mode, hard):
    d = b'\x08' + s('LevelName') + s(name) + b'\x04' + s('LastPlayed') + struct.pack('>q', last) + b'\x03' + s('GameType') + struct.pack('>i', mode) + b'\x01' + s('hardcore') + bytes([hard])
    return gzip.compress(b'\x0a' + s('') + b'\x0a' + s('Data') + d + b'\0\0')
MODS = [('Applied Energistics 2','19.2.17','Un réseau de stockage et d’autocraft fait de matière et d’énergie.'),('Mekanism','10.7.14','Machines, énergie et gaz.'),('Just Dire Things','1.5.7','Goo, outils et machines par paliers.'),('Ender IO','7.1.8','Conduits et machines compactes.'),('RFTools Base','5.0.6','La base commune des RFTools.'),('Jade','15.10.0','Affiche ce que tu regardes.'),('Just Enough Items','19.21.2','Recettes et usages des objets.'),('Sodium','0.6.13','Moteur de rendu plus rapide.'),('Iris Shaders','1.8.8','Shaders compatibles Sodium.'),('Distant Horizons','2.3.2','Voir beaucoup plus loin.'),('FTB Quests','2101.1.9','Livre de quêtes.'),('KubeJS','2101.7.1','Recettes en JavaScript.'),('Sophisticated Backpacks','3.23.6','Sacs à dos améliorables.'),('Create','6.0.6','Mécanique en rotation.')]
I = [('FTB OceanBlock 2','1.21.1','net.neoforged',14,3*H,302400,'Moddé',['ocean 1','ocean 2','ocean 3','nuit','x1','end','snow'],[('Île principale',0,0),('Test AE2',1,0),('Sans mourir',0,1)]),
 ('Technomancie','1.21.1','net.neoforged',12,30*H,96000,'Moddé',['nether','mesa'],[('Bac à sable',1,0)]),
 ('GA-SMP','26.1.2','net.fabricmc.fabric-loader',6,4*24*H,421000,'Serveurs',['foret','x2'],[]),
 ('Vanilla','26.1.2','',0,9*24*H,18000,'',[],[('Nouveau monde',0,0)]),
 ('Neige éternelle','1.20.1','net.minecraftforge',9,40*24*H,50000,'Moddé',[],[('Hiver',0,0)]),
 ('The End, saison 3','1.19.2','net.fabricmc.fabric-loader',5,90*24*H,7200,'Serveurs',[],[('End',0,0)]),
 ('Magie et exploration avec un nom beaucoup trop long','1.12.2','net.minecraftforge',8,200*24*H,3000,'Moddé',[],[('Vieux',0,0)]),
 ('Bêta 1.7.3','b1.7.3','',0,0,0,'',[],[]),('Shaders','1.21.4','net.fabricmc.fabric-loader',4,400*24*H,900,'',[],[]),('Mesa test','1.21.1','net.neoforged',3,500*24*H,900,'',[],[])]
shutil.rmtree(root, ignore_errors=True); os.makedirs(root + '/instances'); os.makedirs(root + '/icons')
open(root + '/prismlauncher.cfg', 'w').write('[General]\nConfigVersion=1.3\nInstanceDir=instances\nMaxMemAlloc=6144\n')
groups = {}
for k, (n, mc, uid, nm, ago, played, g, shots, worlds) in enumerate(I):
    d = f'{root}/instances/{n}'; game = d + '/minecraft'
    for x in ('mods', 'saves', 'screenshots', 'logs'): os.makedirs(f'{game}/{x}')
    if g: groups.setdefault(g, {'hidden': False, 'instances': []})['instances'].append(n)
    open(d + '/instance.cfg', 'w').write(f'[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname="{n}"\niconKey=pack{k}\nlastLaunchTime={now-ago if ago else 0}\ntotalTimePlayed={played}\n')
    if k < 2: open(f'{root}/icons/pack{k}.png', 'wb').write(png([(60,150,190),(170,60,50)][k]))
    comp = [{'uid': 'net.minecraft', 'version': mc}] + ([{'uid': uid, 'version': '1'}] if uid else [])
    json.dump({'components': comp, 'formatVersion': 1}, open(d + '/mmc-pack.json', 'w'))
    for j, (name, ver, about) in enumerate(MODS[:nm]):
        with zipfile.ZipFile(f'{game}/mods/{name.lower().replace(" ","-")}-{ver}.jar' + ('.disabled' if j == 8 else ''), 'w') as z:
            if 'fabric' in uid: z.writestr('fabric.mod.json', json.dumps({'id': name, 'name': name, 'version': ver, 'description': about, 'icon': 'icon.png'}))
            else:
                z.writestr('META-INF/neoforge.mods.toml', f'[[mods]]\nmodId="x"\nversion="${{file.jarVersion}}"\ndisplayName="{name}"\nlogoFile="icon.png"\ndescription=\'\'\'{about}\'\'\'\n')
                z.writestr('META-INF/MANIFEST.MF', f'Manifest-Version: 1.0\r\nImplementation-Version: {ver}\r\n')
            z.writestr('icon.png', png([random.randrange(50, 220) for _ in range(3)]))
    for w, (wn, mode, hard) in enumerate(worlds):
        os.makedirs(f'{game}/saves/{wn}'); open(f'{game}/saves/{wn}/level.dat', 'wb').write(level(wn, now - ago - w * 50 * H, mode, hard)); open(f'{game}/saves/{wn}/icon.png', 'wb').write(png((70, 130, 110)))
    for j, p in enumerate(shots if pics else []):
        t = f'{game}/screenshots/2026-12-{28-j}_21.03.1{j}.png'; shutil.copy(f'{pics}/{p}.png', t); os.utime(t, (now/1000 - j * 9000,) * 2)
    L = ['[20:14:02] [main/INFO]: Loading Minecraft ' + mc, '[20:14:05] [main/WARN]: Reference map not found', '[20:14:09] [Render thread/ERROR]: Failed to load texture', 'java.io.FileNotFoundException: demo:textures/x.png', '\tat net.minecraft.Demo.load(Demo.java:42)', '[20:14:12] [Render thread/INFO]: Created: 1024x512 atlas']
    open(game + '/logs/latest.log', 'w').write('\n'.join(L + [f'[20:15:{i%60:02d}] [Render thread/INFO]: ligne {i}' for i in range(400)]) + '\n')
json.dump({'formatVersion': '1', 'groups': groups}, open(root + '/instgroups.json', 'w'))
# faux Prism : lance un faux « java » dans le dossier de l'instance pendant 20 s
shutil.copy(shutil.which('sleep'), root + '/java')
open(root + '/prismlauncher', 'w').write(f'#!/bin/bash\necho "$@" >> {root}/calls.txt\nwhile [ $# -gt 0 ]; do [ "$1" = --launch ] && I="$2"; shift; done\n[ -z "$I" ] && exit\nsleep 2; cd "{root}/instances/$I/minecraft"; {root}/java ${{DEMO_SECS:-20}}\n[ -n "$DEMO_CRASH" ] && mkdir -p crash-reports && echo boum > crash-reports/crash.txt\n')
os.chmod(root + '/prismlauncher', 0o755)
