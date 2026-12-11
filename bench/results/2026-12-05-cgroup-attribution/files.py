# Attribute already-cached regular-file pages to the service after sampling.
import ctypes, json, mmap, os, stat, struct, sys
from pathlib import Path
P=os.sysconf("SC_PAGE_SIZE")
lib=ctypes.CDLL(None,use_errno=True)
pm=os.open("/proc/self/pagemap",os.O_RDONLY)
cg=os.open("/proc/kpagecgroup",os.O_RDONLY)
inode=Path("/sys/fs/cgroup",sys.argv[1].lstrip("/")).stat().st_ino
def u64(fd,i):
 return struct.unpack("=Q",os.pread(fd,8,8*i))[0]
files={}
for path in [Path('/usr/local/bin/litek8s'),*Path('/var/lib/litek8s').rglob('*')]:
 try:
  s=path.lstat()
  if not stat.S_ISREG(s.st_mode) or s.st_size==0 or s.st_size>256*1024*1024:continue
  with path.open('rb') as f,mmap.mmap(f.fileno(),0,access=mmap.ACCESS_COPY) as m:
   m.madvise(mmap.MADV_RANDOM)
   addr=ctypes.addressof(ctypes.c_byte.from_buffer(m))
   n=(len(m)+P-1)//P
   vec=(ctypes.c_ubyte*n)()
   if lib.mincore(ctypes.c_void_p(addr),ctypes.c_size_t(len(m)),vec): continue
   total=0
   for i,bit in enumerate(vec):
    if not bit&1:continue
    v=m[i*P]; page=u64(pm,addr//P+i)
    if page>>63 and u64(cg,page&((1<<55)-1))==inode:total+=P
   if total:files[str(path)]=total
 except (FileNotFoundError,OSError,ValueError):continue
print(json.dumps(dict(sorted(files.items(),key=lambda kv:-kv[1]))))
