#!/usr/bin/env python3
"""Faux dossiers CurseForge et Modrinth pour tester la migration. usage: autres.py DOSSIER [migrations SQL de l'appli Modrinth]"""
import json, os, shutil, sqlite3, sys, glob
h = sys.argv[1]; shutil.rmtree(h, ignore_errors=True)
def fill(d, n):
    for x in ('mods', 'saves/Mon monde', 'config', 'screenshots'): os.makedirs(f'{d}/{x}')
    open(f'{d}/mods/a.jar', 'wb').write(os.urandom(n)); open(f'{d}/saves/Mon monde/level.dat', 'wb').write(b'x'); open(f'{d}/saves/Mon monde/session.lock', 'w').write('x'); open(f'{d}/config/é.toml', 'w').write('a=1')
c = f'{h}/curseforge/minecraft/Instances/All the Mods 10'; fill(c, 9_000_000)
json.dump({'name': 'All the Mods 10', 'gameVersion': '1.21.1', 'baseModLoader': {'name': 'neoforge-21.1.200', 'minecraftVersion': '1.21.1'}, 'isMemoryOverride': True, 'allocatedMemory': 9216, 'lastPlayed': '2026-12-20T18:00:00Z', 'installedModpack': {'addonID': 925200, 'installedFile': {'id': 77}}}, open(c + '/minecraftinstance.json', 'w', encoding='utf-8-sig'))
c = f'{h}/curseforge/minecraft/Instances/Vanilla'; fill(c, 10); json.dump({'name': 'Vanilla CF', 'gameVersion': '26.4.1', 'baseModLoader': None}, open(c + '/minecraftinstance.json', 'w'))
m = f'{h}/data/ModrinthApp'; fill(m + '/profiles/Fabulously Optimized', 4_000_000); fill(m + '/profiles/Ancien', 100)
db = sqlite3.connect(m + '/app.db'); files = sorted(glob.glob(sys.argv[2] + '/*.sql')) if len(sys.argv) > 2 else []
def old(p, n): db.execute("INSERT INTO profiles (path, install_stage, name, game_version, mod_loader, mod_loader_version, groups, created, modified, last_played, submitted_time_played, recent_time_played, override_extra_launch_args, override_custom_env_vars, override_mc_memory_max) VALUES (?, 'installed', ?, '1.21.1', 'fabric', '0.16.9', jsonb('[]'), 1, 1, 1766000000, 7000, 200, jsonb('[]'), jsonb('[]'), 5000)", (p, n))
for k, f in enumerate(files):
    if k == 1: old('Fabulously Optimized', 'Fabulously Optimized'); old('Ancien', 'Ancien')
    try: db.executescript(open(f).read())
    except sqlite3.Error as e: print(os.path.basename(f), e)
    if len(sys.argv) > 3 and k == int(sys.argv[3]): break
db.commit(); print([r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE name IN ('profiles', 'instances', 'instance_content_sets')")])
try: print(db.execute('SELECT i.path, s.game_version, s.loader, s.loader_version, json(o.overrides) FROM instances i JOIN instance_content_sets s ON s.id = i.applied_content_set_id LEFT JOIN instance_launch_overrides o ON o.instance_id = i.id').fetchall())
except sqlite3.Error as e: print(e)
