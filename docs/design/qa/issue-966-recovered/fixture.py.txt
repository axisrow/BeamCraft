from pathlib import Path
import tempfile,json,subprocess
root=Path(tempfile.mkdtemp(prefix='beamcraft-966-'))
print(root,flush=True)
store=root/'store'
store.mkdir()
def run(cmd,*args):
 p=subprocess.run(['target/debug/beamcraft',cmd,'--store',store,*args],capture_output=True)
 assert p.returncode==0,p.stdout[:400]
 return json.loads(p.stdout)
def uid(n):return '019a7bf0-0000-7000-8000-000000946'+str(n)
run('define-material','--name','FixtureSteel','--density','7850')
run('define-fastener','--fastener-library','assets/libraries/synthetic-fasteners.usda','--designation','SYN-BOLT-12x50')
for i,k,a,b,d in [(101,'column','0,0,0','0,0,1000','300 220 12 15'),(102,'beam','0,162,500','0,1000,500','180 100 8 12')]:
 h,w,t,f=d.split()
 profile=run('define-profile',*f'--family i_shape --h {h} --b {w} --tw {t} --tf {f} --r 0'.split())
 run('create-member','--new-id',uid(i),'--kind',k,'--start',a,'--end',b,'--material','FixtureSteel','--profile-digest',profile['definition']['digest'])
work=root/'work'
work.mkdir()
run('create-workspace','--workspace-dir',work,'--user-id','019a7bf0-0000-7000-8000-000000719001')
store=work
base=run('open-revision')['manifest_digest']
script=root/'place.json'
script.write_text(json.dumps([s.split() for s in [
 f'create-plate --store {store} --name EP1 --material FixtureSteel --new-id {uid(103)} --width 180 --length 300 --thickness 12 --plane -90,162,350,1,0,0,0,0,1 --op-id {uid(111)}',
 f'create-weld --store {store} --name W1 --new-id {uid(104)} --main {uid(102)} --secondary {uid(103)} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id {uid(112)}',
 f'create-bolt-group --store {store} --name BG1 --new-id {uid(105)} --parts {uid(101)},{uid(103)} --designation SYN-BOLT-12x50 --point1 0,162,350 --point2 0,162,650 --plane-normal 0,1,0 --offset-start 40 --count 2 --pitch 220 --row-spacings 130 --cut-depth 80 --op-id {uid(113)}']]))
print(run('run-script','--file',script,'--atomic-base',base)['outcome'])
for cmd in ['inspect-elements','welds','bolts','assemblies','check-model']:
 r=run(cmd)
 (root/(cmd+'.json')).write_text(json.dumps(r,indent=2))
 if cmd=='inspect-elements':
  for e in r['plates']+r['members']:print(e['element_id'],[x['generated_by'] for x in e['hole_records']])
 if cmd=='check-model':print(r['status'])
