"""Real traffic through a private network, counted by the real helper.

    unshare -Urn python3 tools/check/traffic.py
"""
import subprocess,time,json,os,sys
B=os.path.dirname(os.path.abspath(__file__))+'/../../target/debug/task-manager'; sh=lambda c: subprocess.run(c,shell=True,check=True)
inner=subprocess.Popen(['unshare','-n','sleep','60']); time.sleep(.4)
sh(f'ip link add va type veth peer name vb netns {inner.pid} && ip addr add 10.9.0.1/24 dev va && ip link set va up')
ns=['nsenter','-n','-t',str(inner.pid)]
subprocess.run(ns+['sh','-c','ip addr add 10.9.0.2/24 dev vb && ip link set vb up'],check=True)
peer=subprocess.Popen(ns+['python3','-c','''
import socket,threading
t=socket.create_server(("10.9.0.2",9000)); u=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); u.bind(("10.9.0.2",9001))
threading.Thread(target=lambda:[u.recv(2000) for _ in iter(int,1)],daemon=True).start()
c,_=t.accept(); [(c.sendall(b"x"*50_000),__import__("time").sleep(.01)) for _ in range(100)]; c.recv(1)
'''])
time.sleep(.6)
h=subprocess.Popen([B,'--read-all-processes'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True); h.stdout.readline()
def ask():
    t=time.time(); h.stdin.write('\n'); h.stdin.flush(); r=json.loads(h.stdout.readline()); return r,(time.time()-t)*1000
ask()
tcp=subprocess.Popen(['python3','-c','import socket,time\ns=socket.create_connection(("10.9.0.2",9000)); n=0\nwhile n<5_000_000: n+=len(s.recv(65536))\ntime.sleep(9)'])
udp=subprocess.Popen(['python3','-c','import socket,time\ns=socket.socket(socket.AF_INET,socket.SOCK_DGRAM)\nfor i in range(1000): s.sendto(b"y"*1000,("10.9.0.2",9001)); time.sleep(.001)\ntime.sleep(9)'])
tot={}
for i in range(4):
    time.sleep(.7); r,ms=ask()
    for p,n in r['network']: tot[p]=tot.get(p,0)+n
ok=lambda name,n,least,most: print('[traffic]','ok  ' if n and least<=n<=most else 'FAIL',name,n) or bool(n and least<=n<=most)
good=[ok('TCP 5,000,000 bytes',tot.get(tcp.pid),4_800_000,5_400_000),ok('UDP 1,028,000 bytes',tot.get(udp.pid),1_000_000,1_028_000)]
h.stdin.close(); h.wait(5)
for p in (tcp,udp,peer,inner): p.kill()
sys.exit(0 if all(good) else 1)
