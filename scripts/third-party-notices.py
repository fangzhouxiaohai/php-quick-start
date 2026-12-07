"""Collect dependency notices from the exact lockfile dependency set."""
import json,subprocess
from pathlib import Path
root=Path(__file__).resolve().parents[1]
metadata=json.loads(subprocess.check_output(['cargo','metadata','--format-version=1','--locked'],cwd=root,text=True))
parts=['PHP Quick Start — Third-party notices\n\nRuntime programs downloaded by the app retain their respective upstream licenses. This document covers the build dependencies recorded in Cargo.lock and installed npm packages. Inclusion does not change upstream licenses.\n']
for pkg in sorted(metadata['packages'],key=lambda p:(p['name'],p['version'])):
    if not pkg.get('source'):continue
    parts.append(f"\n{'='*72}\n{pkg['name']} {pkg['version']}\nLicense: {pkg.get('license') or 'See upstream files'}\n{pkg.get('repository') or ''}\n")
    folder=Path(pkg['manifest_path']).parent
    for file in sorted(folder.iterdir()):
        if file.is_file() and file.name.upper().startswith(('LICENSE','COPYING','NOTICE')) and file.stat().st_size<200000:
            parts.append('\n'+file.name+'\n'+file.read_text(errors='replace')+'\n')
for file in sorted((root/'node_modules').glob('**/LICENSE*')):
    if file.is_file() and file.stat().st_size<100000:
        parts.append(f"\n{'='*72}\n{file.relative_to(root/'node_modules')}\n{file.read_text(errors='replace')}\n")
(root/'THIRD_PARTY_NOTICES.txt').write_text(''.join(parts))
print('Dependency notices generated')
