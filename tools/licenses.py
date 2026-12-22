# Собирает THIRD-PARTY-LICENSES.txt: лицензии библиотек, которые вшиты в программы.
# Запуск из корня репозитория: python tools/licenses.py
import json, os, re, subprocess

TARGET = 'x86_64-pc-windows-msvc'
meta = json.loads(subprocess.run(['cargo', 'metadata', '--format-version', '1', '--filter-platform', TARGET], capture_output=True, check=True).stdout)
packages = {p['id']: p for p in meta['packages']}
nodes = {n['id']: n for n in meta['resolve']['nodes']}


def is_macro(p):
    return any('proc-macro' in t['kind'] for t in p['targets'])


# Только то, что попадает в exe: без макросов и того, что нужно лишь при сборке.
linked, queue = set(), [meta['resolve']['root']]
while queue:
    node = nodes[queue.pop()]
    for dep in node['deps']:
        if any(k['kind'] is None for k in dep['dep_kinds']) and dep['pkg'] not in linked and not is_macro(packages[dep['pkg']]):
            linked.add(dep['pkg'])
            queue.append(dep['pkg'])

texts = {}
for p in sorted((packages[i] for i in linked), key=lambda p: (p['name'], p['version'])):
    folder = os.path.dirname(p['manifest_path'])
    files = sorted(f for f in os.listdir(folder) if re.match(r'(?i)(licen[sc]e|copying|unlicense)', f))
    # Где лицензия на выбор, берём MIT: она короче и совпадает с нашей.
    mit = [f for f in files if 'mit' in f.lower()]
    chosen = (mit or files)[:1]
    text = open(os.path.join(folder, chosen[0]), encoding='utf-8').read().strip() if chosen else f'License: {p["license"]}. Authors: {", ".join(p["authors"]) or "see " + str(p["repository"])}.'
    texts.setdefault(text.replace('\r\n', '\n'), []).append(f'{p["name"]} {p["version"]}')

sysroot = subprocess.run(['rustc', '--print', 'sysroot'], capture_output=True, text=True, check=True).stdout.strip()
unicode = open(os.path.join(sysroot, 'share/doc/rust/licenses/Unicode-3.0.txt'), encoding='utf-8').read().strip()

with open('THIRD-PARTY-LICENSES.txt', 'w', encoding='utf-8', newline='\n') as out:
    out.write('''HW Widget is built from its own code (see LICENSE) and the components below.

PawnIO modules IntelMSR.bin and AMDFamily17.bin, version 0.2.12, are embedded unmodified.
Copyright (C) namazso. License: LGPL-2.1-or-later, see PawnIO-Modules-COPYING.txt.
Source code: assets/pawnio-modules-src in https://github.com/NikDarkq/hw-widget and in the source archive of every release.
Original: https://github.com/namazso/PawnIO.Modules/tree/0.2.12

PawnIO_setup.exe 2.2.0, the installer of the signed PawnIO driver (https://pawnio.eu), is not covered by the MIT license.
Copyright 2026 namazso, all rights reserved. It is passed on unmodified, as it allows itself:
"This installer can be redistributed unmodified."

The Rust standard library and what is built into it: compiler_builtins, rustc-demangle, gimli, addr2line, object, memchr.
License: MIT, the same text as for bitflags below.
Copyright (c) The Rust Project Contributors
Copyright (c) 2014 Alex Crichton
Copyright (c) 2015 The Rust Project Developers
Copyright (c) 2016-2018 The gimli Developers
Copyright (c) 2015 The Gimli Developers
Copyright (c) 2015 Andrew Gallant

Unicode tables in the Rust standard library:

''' + unicode + '''

The released programs contain start-up code of the MinGW-w64 runtime:

Copyright (c) 2009, 2010, 2011, 2012, 2013 by the mingw-w64 project

This license has been certified as open source. It has also been designated
as GPL compatible by the Free Software Foundation (FSF).

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

   1. Redistributions in source code must retain the accompanying copyright
      notice, this list of conditions, and the following disclaimer.
   2. Redistributions in binary form must reproduce the accompanying
      copyright notice, this list of conditions, and the following disclaimer
      in the documentation and/or other materials provided with the
      distribution.
   3. Names of the copyright holders must not be used to endorse or promote
      products derived from this software without prior written permission
      from the copyright holders.
   4. The right to distribute this software or to use it for any purpose does
      not give you the right to use Servicemarks (sm) or Trademarks (tm) of
      the copyright holders.  Use of them is covered by separate agreement
      with the copyright holders.
   5. If any files are modified, you must cause the modified files to carry
      prominent notices stating that you changed the files and the date of
      any change.

Disclaimer

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS ``AS IS'' AND ANY EXPRESSED
OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES
OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO
EVENT SHALL THE COPYRIGHT HOLDERS BE LIABLE FOR ANY DIRECT, INDIRECT,
INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA,
OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE,
EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
''')
    for text, names in texts.items():
        out.write('\n' + '=' * 100 + '\n' + ', '.join(names) + '\n' + '=' * 100 + '\n\n' + text + '\n')
print(len(linked), 'библиотек,', len(texts), 'разных текстов')
