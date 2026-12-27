import json, sys,pathlib,subprocess,os,time
pid=subprocess.check_output(['systemctl','show','-p','MainPID','--value','native-csi'],text=True).strip()
def sample(pid,binary):
 p=pathlib.Path('/proc',pid)
 if not (p/'exe').samefile(binary):raise ValueError('unexpected binary')
 fields=(p/'stat').read_text().split(') ',1)[1].split()
 pss={k:int(v.split()[0]) for k,v in (l.split(':',1) for l in (p/'smaps_rollup').read_text().splitlines()) if k.startswith('Pss')}
 return dict(pid=int(pid),pss=pss['Pss'],file=pss['Pss_File'],anon=pss['Pss_Anon'],start=int(fields[19]),ticks=sum(map(int,fields[11:13])))
group=pathlib.Path('/sys/fs/cgroup/litek8s/shims/cgroup.procs')
print(json.dumps(dict(phase=sys.argv[1],hz=os.sysconf("SC_CLK_TCK"),uptime=time.monotonic(),server=sample(pid,'litek8s'),monitors=[sample(p,'litek8s-shim') for p in group.read_text().split()] if group.exists() else [])))
