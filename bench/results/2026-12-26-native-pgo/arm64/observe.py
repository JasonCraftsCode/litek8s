#!/usr/bin/python3
import json, os, re, subprocess, sys
from pathlib import Path
args=sys.argv[1:]
if '--crate-name' not in args or args[args.index('--crate-name')+1]!='litek8s' or not any('profile-use=' in a for a in args):
    os.execv(args[0],args)
base=Path('/results/diagnostic-'+args[args.index('--crate-type')+1])
flags=['-pgo-warn-missing-function','-no-pgo-warn-mismatch=false','-no-pgo-warn-mismatch-comdat-weak=false','-pgo-view-counts=text']
# Filter the binary probe so parallel codegen units cannot interleave LLVM output.
if args[args.index('--crate-type')+1]=='bin':
    flags.append('-view-bfi-func-name=_RNCNvNtNtCshmfdrxFz1jn_7litek8s4kube5agent28node_agent_with_integrations0CsgwjEpf8UW1B_7litek8s')
out=dict(missing=0,mismatched=0,nonzero_mismatches=0,discarded_upper_bound=0)
p=subprocess.Popen(args+['-Cllvm-args='+f for f in flags],stderr=subprocess.PIPE)
name=None
probe=0
for line in p.stderr:
    if b'count discarded' in line and b' Hash = ' in line:
        key='missing' if b'no profile data available for function' in line else 'mismatched'
        count=int(re.search(rb'up to ([0-9]+) count discarded',line)[1])
        out[key]+=1
        if key=='mismatched':
            out['nonzero_mismatches']+=int(count!=0)
            out['discarded_upper_bound']+=count
    elif line.startswith(b'pgo-view-counts: '):
        name=line.strip()
    elif line.startswith(b'block-frequency-info: '):
        pass
    elif line.startswith(b' - ') and b'count = ' in line:
        if name and b'7litek8s4kube' in name and len(name)<175:
            match=re.search(rb'count = ([0-9]+)\s*$',line)
            if match and re.search(rb'int = [0-9]+, count = ',line) and probe<int(match[1])<2**64:
                probe=int(match[1])
                base.with_suffix('.txt').write_bytes(name+b'\nblock-frequency-info: '+name.split(b': ',1)[1]+b'\n'+line)
    else:
        sys.stderr.buffer.write(line)
result=p.wait()
out['probe_count']=probe
base.with_suffix('.json').write_text(json.dumps(out,indent=2)+'\n')
sys.exit(result)
