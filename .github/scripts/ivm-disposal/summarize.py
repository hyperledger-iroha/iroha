from pathlib import Path
from collections import defaultdict
import json,os,statistics as s
o=Path(os.environ['GITHUB_WORKSPACE'])/'report'; data={}
for name,count in [('erasure',4),('runtime',2)]:
 groups=defaultdict(list)
 for row in (o/(name+'.csv')).read_text().splitlines():
  v=list(map(int,row.split(',')));groups[tuple(v[:count])].append(v[count:])
 data[name]={str(k):[s.median(col) for col in zip(*rows)] for k,rows in groups.items()}
print(json.dumps(data,indent=2));(o/'summary.json').write_text(json.dumps(data,indent=2)+'\n')
