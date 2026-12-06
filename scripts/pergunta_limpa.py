"""Limpa uma captura de `pergunta_captura.py` para virar fixture: troca caminhos, IDs e listas
pessoais (skills, comandos, MCPs) por valores genéricos.

    python -I scripts/pergunta_limpa.py captura.ndjson tests/fixtures/stream/nome.ndjson
"""

import json, re, sys, uuid
src, dst = sys.argv[1], sys.argv[2]
ids = {}
def fix_uuid(m):
    return ids.setdefault(m.group(0), str(uuid.UUID(int=len(ids) + 1)))
out = []
for line in open(src, encoding='utf-8'):
    if line.startswith('// resposta do Prumo: '):
        line = line[len('// resposta do Prumo: '):]
    v = json.loads(line)
    if v.get('type') == 'control_response' and v['response'].get('request_id') == 'init-1':
        v['response']['response'] = {'commands': [], 'agents': [], 'models': []}
    for k in ('credential_expires_at', 'messaging_socket_path'):
        v.pop(k, None)
    if v.get('type') == 'system' and v.get('subtype') == 'init':
        for k in ('slash_commands', 'skills', 'plugins', 'agents', 'mcp_servers', 'tools'):
            if k in v:
                v[k] = []
    if v.get('type') == 'system' and v.get('subtype') == 'thinking_tokens':
        continue
    if v.get('type') == 'assistant':
        for b in v['message']['content']:
            if b.get('type') == 'thinking':
                b['signature'] = ''
    s = json.dumps(v, ensure_ascii=False, separators=(',', ':'))
    s = re.sub(r'prumo-pergunta-[a-z0-9_]+', 'prumo-protocolo', s)
    s = s.replace('Thiago', 'usuario')
    s = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', fix_uuid, s)
    s = re.sub(r'(planeje-criar-um-arquivo-)[a-z-]+?(-of-)', r'\1exemplo\2', s)
    out.append(s)
open(dst, 'w', encoding='utf-8', newline='\n').write('\n'.join(out) + '\n')
