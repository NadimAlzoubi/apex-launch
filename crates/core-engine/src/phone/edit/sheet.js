// --- Excel: how numbers are shown
const FORMATS={1:"0",2:"0.00",3:"#,##0",4:"#,##0.00",5:"$#,##0;-$#,##0",6:"$#,##0;[Red]-$#,##0",7:"$#,##0.00;-$#,##0.00",8:"$#,##0.00;[Red]-$#,##0.00",9:"0%",10:"0.00%",11:"0.00E+00",15:"d-mmm-yy",16:"d-mmm",17:"mmm-yy",18:"h:mm AM/PM",19:"h:mm:ss AM/PM",20:"h:mm",21:"h:mm:ss",22:"d/m/yyyy h:mm",37:"#,##0;(#,##0)",38:"#,##0;[Red](#,##0)",39:"#,##0.00;(#,##0.00)",40:"#,##0.00;[Red](#,##0.00)",41:"#,##0;-#,##0;\"-\";@",42:"$ #,##0;-$ #,##0;\"-\";@",43:"#,##0.00;-#,##0.00;\"-\";@",44:"$ #,##0.00;-$ #,##0.00;\"-\";@",45:"mm:ss",46:"[h]:mm:ss",47:"mm:ss.0",48:"##0.0E+0",49:"@"};
const pad=(n,l=2)=>String(n).padStart(l,"0");
// Days since the end of 1899, and back. Excel believes in a 29 February 1900.
const dateOf=n=>new Date(Math.round(((n<60?n+1:n)-25569)*864e5));
const serialOf=(y,m,d,h=0,i=0,s=0)=>{const n=Date.UTC(y,m-1,d,h,i,s)/864e5+25569;return n<61?n-1:n};
const general=v=>{if(!isFinite(v))return"#NUM!";const a=Math.abs(v);if(a!==0&&(a>=1e11||a<1e-9)){const[m,e]=v.toExponential(5).split("e");return String(+m)+"E"+e[0]+pad(e.slice(1))}return String(+v.toPrecision(11)).replace(/e.*/,"")};
const bare=f=>f.replace(/"[^"]*"|\\.|_.|\*./g,"");
const isDateFormat=f=>!!f&&f!=="General"&&/[ymdhs]/i.test(bare(f).replace(/\[(?!h+\]|m+\]|s+\])[^\]]*\]/gi,"").replace(/general/gi,""));
function format(v,code,is1904){
  if(v===null||v===undefined)return{text:""};if(typeof v==="boolean")return{text:v?"TRUE":"FALSE"};if(v&&v.e)return{text:v.e};
  const parts=(code||"General").match(/(?:"[^"]*"|\\.|\[[^\]]*\]|[^;])+|(?<=;)(?=;|$)/g)||["General"];
  if(typeof v==="string"){const f=parts[3]??(parts.length===1&&/@/.test(bare(parts[0]))?parts[0]:null);return{text:f===null?v:literal(f).replace("@",()=>v)}}
  let at=0,n=v;const cond=p=>/\[(<=|>=|<>|<|>|=)(-?[\d.]+)\]/.exec(p);
  if(cond(parts[0])){at=parts.slice(0,3).findIndex(p=>{const c=cond(p);if(!c)return true;const x=+c[2];return{"<":v<x,">":v>x,"=":v===x,"<=":v<=x,">=":v>=x,"<>":v!==x}[c[1]]});if(at<0)at=0}
  else if(v<0&&parts.length>1&&parts[1]!==""){at=1;n=-v}else if(v===0&&parts.length>2)at=2;
  let f=parts[at]??"";const red=/\[(red|blue|green|magenta|cyan|yellow|color ?\d+)\]/i.exec(f),colour=red&&{red:"c00000",blue:"0000c0",green:"007a00",magenta:"a000a0",cyan:"008080",yellow:"806000"}[red[1].toLowerCase()];
  f=f.replace(/\[\$([^\]-]*)(-[^\]]*)?\]/g,(_,c)=>c?`"${c}"`:"").replace(/\[(?!h+\]|m+\]|s+\])[^\]]*\]/gi,"");
  if(/^general$/i.test(f.trim())||bare(f).includes("?/"))return{text:general(at===1?-v:v),colour};if(isDateFormat(f))return{text:dateText(v+(is1904?1462:0),f),colour};
  return{text:numberText(n,f),colour}}
const literal=f=>f.replace(/"([^"]*)"|\\(.)|_.|\*./g,(_,q,c)=>q??c??"");
function numberText(n,f){
  const sign=n<0;n=Math.abs(n);const marks=[];let p=f.replace(/"([^"]*)"|\\(.)|_(.)|\*./g,(_,q,c,s)=>{marks.push(q??c??(s?" ":""));return"\u0001"});
  const m=/[0#?][0#?,.]*(?:[eE][+-][0#?]+)?|\.[0#?]+/.exec(p);const fill=t=>t.replace(/\u0001/g,()=>marks.shift());if(!m)return fill((sign?"-":"")+p.replace("@",general(n)));
  const per=(p.match(/%/g)||[]).length;n*=100**per;let c=m[0],out;
  const ex=/[eE]([+-])([0#?]+)/.exec(c);
  if(ex){const d=(c.split(/[eE]/)[0].split(".")[1]||"").length,[a,e]=n.toExponential(d).split("e");out=a+"E"+(e[0]==="-"?"-":ex[1]==="+"?"+":"")+pad(e.slice(1),ex[2].length)}
  else{while(c.endsWith(",")){n/=1000;c=c.slice(0,-1)}let[w,d=""]=c.split(".");const group=/[0#?],[0#?]/.test(w);w=w.replace(/,/g,"");const need=(d.match(/0/g)||[]).length,digits=w.replace(/[#?]/g,"").length;
    let[a,b=""]=(n<1e21?Number(Math.round(+(n+"e"+d.length))+"e-"+d.length||n):n).toFixed(Math.min(20,d.length)).split(".");while(b.length>need&&b.endsWith("0"))b=b.slice(0,-1);if(a==="0"&&!digits)a="";a=a.padStart(digits,"0");if(group)a=a.replace(/\B(?=(\d{3})+$)/g,",");out=a+(b||c.endsWith(".")?"."+b:"")}
  const front=p.slice(0,m.index),rear=p.slice(m.index+m[0].length);return(sign&&/[1-9]/.test(out)?"-":"")+fill(front+out+rear).replace(/[#?](?=[^0-9]*$)/g,"")}
function dateText(v,f){
  const d=dateOf(v),h=d.getUTCHours(),half=/am\/pm|a\/p/i.test(f),lang=isArabic?"ar-u-nu-latn-ca-gregory":"en",name=o=>new Intl.DateTimeFormat(lang,{timeZone:"UTC",...o}).format(d);let wasHour=false;
  const list=f.match(/"[^"]*"|\\.|_.|\*.|\[h+\]|\[m+\]|\[s+\]|am\/pm|a\/p|y+|m+|d+|h+|s+(?:\.0+)?|[^ymdhs]/gi)||[];
  return list.map((t,i)=>{const k=t[0].toLowerCase(),l=t.length;
    if(t[0]==='"')return t.slice(1,-1);if(t[0]==="\\")return t[1];if(t[0]==="_")return" ";if(t[0]==="*")return"";
    if(t[0]==="["&&/^\[[hms]/i.test(t)){const u=t[1].toLowerCase();wasHour=true;return String(Math.floor(v*{h:24,m:1440,s:86400}[u]+1e-6))}
    if(/^a/i.test(t)&&t.includes("/"))return h<12?(isArabic?"ص":"AM"):(isArabic?"م":"PM");
    if(k==="y")return l>2?String(d.getUTCFullYear()):pad(d.getUTCFullYear()%100);
    if(k==="h"){wasHour=true;const x=half?h%12||12:h;return l>1?pad(x):String(x)}
    if(k==="s"){const[a,b]=t.split(".");const x=pad(d.getUTCSeconds(),a.length>1?2:1);return b?x+"."+String(d.getUTCMilliseconds()).padStart(3,"0").slice(0,b.length):x}
    if(k==="m"){const next=list.slice(i+1).find(x=>/^[ymdhs]/i.test(x));if((wasHour&&l<3)||(next&&/^s/i.test(next)&&l<3)){wasHour=false;return l>1?pad(d.getUTCMinutes()):String(d.getUTCMinutes())}
      return l===1?String(d.getUTCMonth()+1):l===2?pad(d.getUTCMonth()+1):name({month:l===3?"short":"long"})}
    if(k==="d")return l===1?String(d.getUTCDate()):l===2?pad(d.getUTCDate()):name({weekday:l===3?"short":"long"});return t}).join("")}

// --- formulas: enough of them to keep the sums right while something is typed.
// What is not known here is left to Excel, and shown so.
class Later extends Error{}
const bad=e=>({e}),isBad=v=>!!v&&typeof v==="object"&&v.e!==undefined;
const PART=/\s+|"(?:[^"]|"")*"|#[A-Z][A-Z0-9\/]*[!?]?|(?:'(?:[^']|'')+'|[\w.\u0080-\uffff]+)!|\$?[A-Za-z]{1,3}\$?[1-9]\d*(?![\w.(])|\$?[A-Za-z]{1,3}:\$?[A-Za-z]{1,3}(?![\w(])|\$?\d+:\$?\d+|(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?|[A-Za-z_\\\u0080-\uffff][\w.\u0080-\uffff]*|<>|<=|>=|[^\s]/gy;
const split=f=>{PART.lastIndex=0;return f.match(PART)||[]};
const numberOf=s=>{let n=0;for(const c of s.toUpperCase())n=n*26+c.charCodeAt(0)-64;return n-1};
const REF=/^(\$?)([A-Za-z]{1,3})(\$?)([1-9]\d*)$/;
const shift=(f,dr,dc)=>split(f).map(t=>{let m=REF.exec(t);if(m){const c=m[1]?numberOf(m[2]):numberOf(m[2])+dc,r=m[3]?+m[4]:+m[4]+dr;return c<0||r<1?"#REF!":m[1]+letters(c)+m[3]+r}
  m=/^(\$?)([A-Za-z]{1,3}):(\$?)([A-Za-z]{1,3})$/.exec(t);if(m)return m[1]+letters(numberOf(m[2])+(m[1]?0:dc))+":"+m[3]+letters(numberOf(m[4])+(m[3]?0:dc));m=/^(\$?)(\d+):(\$?)(\d+)$/.exec(t);if(m)return m[1]+(+m[2]+(m[1]?0:dr))+":"+m[3]+(+m[4]+(m[3]?0:dr));return t}).join("");
function parse(f,names,deep=0){
  const t=split(f).filter(x=>!/^\s+$/.test(x));let i=0;const LAST=1048575;
  const level=(ops,next)=>()=>{let a=next();while(ops.includes(t[i])){const o=t[i++];a=["op",o,a,next()]}return a};
  const unary=()=>{if(t[i]==="-"){i++;return["neg",unary()]}if(t[i]==="+"){i++;return unary()}let a=atom();while(t[i]==="%"){i++;a=["op","/",a,["v",100]]}return a};
  const ref=(x,sheet)=>{let m=REF.exec(x);if(m){const c=numberOf(m[2]),r=m[4]-1;let b=null;if(t[i]===":"&&REF.test(t[i+1]||"")){b=REF.exec(t[i+1]);i+=2}const c2=b?numberOf(b[2]):c,r2=b?b[4]-1:r;return["ref",sheet,Math.min(r,r2),Math.min(c,c2),Math.max(r,r2),Math.max(c,c2)]}
    m=/^\$?([A-Za-z]{1,3}):\$?([A-Za-z]{1,3})$/.exec(x);if(m)return["ref",sheet,0,numberOf(m[1]),LAST,numberOf(m[2])];m=/^\$?(\d+):\$?(\d+)$/.exec(x);if(m)return["ref",sheet,m[1]-1,0,m[2]-1,16383];return null};
  const atom=()=>{
    const x=t[i++];if(x===undefined)throw new Later();
    if(x==="("){const a=top();if(t[i++]!==")")throw new Later();return a}if(x[0]==='"')return["v",x.slice(1,-1).replace(/""/g,'"')];if(x[0]==="#")return["v",bad(x)];
    if(x.endsWith("!")&&x.length>1){const s=x[0]==="'"?x.slice(1,-2).replace(/''/g,"'"):x.slice(0,-1),r=ref(t[i++]||"",s);if(!r)throw new Later();return r}
    const r=ref(x,null);if(r)return r;if(/^[\d.]/.test(x))return["v",+x];if(/^true$/i.test(x)&&t[i]!=="(")return["v",true];if(/^false$/i.test(x)&&t[i]!=="(")return["v",false];
    if(t[i]==="("){i++;const args=[];if(t[i]===")"){i++;return["f",x.toUpperCase(),args]}for(;;){args.push(t[i]===","||t[i]===")"?["v",null]:top());const y=t[i++];if(y===")")break;if(y!==",")throw new Later()}return["f",x.toUpperCase().replace(/^_XLFN\./,""),args]}
    const n=names.get(x.toLowerCase());if(n&&deep<5)return parse(n,names,deep+1);throw new Later()};
  const power=level(["^"],unary),times=level(["*","/"],power),plus=level(["+","-"],times),join=level(["&"],plus),top=level(["=","<>","<",">","<=",">="],join);
  const a=top();if(i<t.length)throw new Later();return a}
const Sum=(()=>{
  const num=v=>{if(isBad(v))throw v;if(v===null||v===undefined||v==="")return v===""?(()=>{throw bad("#VALUE!")})():0;if(typeof v==="boolean")return+v;if(typeof v==="number")return v;const n=Number(String(v).replace(/,/g,""));if(isNaN(n))throw bad("#VALUE!");return n};
  const str=v=>{if(isBad(v))throw v;return v===null||v===undefined?"":typeof v==="boolean"?v?"TRUE":"FALSE":typeof v==="number"?String(+v.toPrecision(15)):v};
  const yes=v=>{if(isBad(v))throw v;if(typeof v==="string"){if(/^true$/i.test(v))return true;if(/^false$/i.test(v))return false;throw bad("#VALUE!")}return!!v};
  const order=(a,b)=>{const k=v=>v===null||typeof v==="number"?0:typeof v==="string"?1:2;if(a===null)a=typeof b==="string"?"":typeof b==="boolean"?false:0;if(b===null)b=typeof a==="string"?"":typeof a==="boolean"?false:0;if(k(a)!==k(b))return k(a)-k(b);if(typeof a==="string"){a=a.toLowerCase();b=b.toLowerCase()}return a<b?-1:a>b?1:0};
  const test=c=>{if(isBad(c))throw c;const m=/^(<=|>=|<>|<|>|=)?([\s\S]*)$/.exec(str(c)),o=m[1]||"=",t=m[2],n=t!==""&&!isNaN(Number(t))?Number(t):null;
    if(n!==null)return v=>{const x=typeof v==="number"?v:o==="="&&typeof v==="string"&&v!==""&&!isNaN(Number(v))?Number(v):null;if(x===null)return o==="<>";return{"=":x===n,"<>":x!==n,"<":x<n,">":x>n,"<=":x<=n,">=":x>=n}[o]};
    if(o==="="||o==="<>"){const re=new RegExp("^"+t.replace(/~([*?~])|([*?])|([.+^${}()|[\]\\])/g,(_,a,b,c)=>a?safe(a):b?(b==="*"?"[\\s\\S]*":"[\\s\\S]"):"\\"+c)+"$","i");return v=>{const is=t===""?v===null||v==="":typeof v==="string"&&re.test(v);return o==="="?is:!is}}
    return v=>typeof v==="string"&&{"<":order(v,t)<0,">":order(v,t)>0,"<=":order(v,t)<=0,">=":order(v,t)>=0}[o]};
  const round=(n,d,f)=>{const k=10**Math.abs(d),x=d>=0?n*k:n/k,r=f(+x.toPrecision(15));return d>=0?r/k:r*k};
  return function evaluate(tree,ctx){
    const run=n=>{switch(n[0]){case"v":return n[1];case"ref":return{sheet:n[1],r1:n[2],c1:n[3],r2:n[4],c2:n[5]};case"neg":return-num(one(run(n[1])));
      case"op":{const a=one(run(n[2])),b=one(run(n[3])),o=n[1];if(isBad(a))throw a;if(isBad(b))throw b;if(o==="&")return str(a)+str(b);if("=<><=>=".includes(o)){const c=order(a,b);return{"=":c===0,"<>":c!==0,"<":c<0,">":c>0,"<=":c<=0,">=":c>=0}[o]}
        const x=num(a),y=num(b);if(o==="/"&&y===0)throw bad("#DIV/0!");const r=o==="+"?x+y:o==="-"?x-y:o==="*"?x*y:o==="/"?x/y:x**y;if(!isFinite(r))throw bad("#NUM!");return o==="+"||o==="-"?+(Math.abs(r)<Math.abs(x)*1e-15?0:r):r}
      case"f":{const f=FN[n[1]];if(!f)throw new Later();return f(n[2])}}throw new Later()};
    const isRef=v=>!!v&&v.r1!==undefined,one=v=>{if(!isRef(v))return v===undefined?null:v;if(v.r1===v.r2&&v.c1===v.c2)return ctx.cell(v.sheet,v.r1,v.c1);
      // Of a whole column, a cell takes what stands in its own row.
      if(isWhole)throw new Later();if(v.c1===v.c2&&ctx.r>=v.r1&&ctx.r<=v.r2)return ctx.cell(v.sheet,ctx.r,v.c1);if(v.r1===v.r2&&ctx.c>=v.c1&&ctx.c<=v.c2)return ctx.cell(v.sheet,v.r1,ctx.c);throw bad("#VALUE!")};let isWhole=false;
    const val=a=>one(run(a)),list=v=>isRef(v)?ctx.range(v):[v],grid=v=>isRef(v)?ctx.grid(v):[[v]];
    // Numbers of all arguments; text in cells does not count.
    const nums=args=>{const out=[];for(const a of args){const v=run(a);if(isRef(v)){for(const x of ctx.range(v)){if(isBad(x))throw x;if(typeof x==="number")out.push(x)}}else out.push(num(v))}return out};
    const sum=l=>{let s=0,c=0;for(const x of l){const y=x-c,t=s+y;c=t-s-y;s=t}return s},need=l=>{if(!l.length)throw bad("#DIV/0!");return l};
    const many=(args,from)=>{const first=grid(run(args[from])).flat(),ok=first.map(()=>true);for(let i=from;i<args.length;i+=2){const g=grid(run(args[i])).flat(),t=test(val(args[i+1]));if(g.length!==ok.length)throw bad("#VALUE!");g.forEach((v,k)=>{if(ok[k]&&!t(v))ok[k]=false})}return ok};
    const plain=v=>v.filter(x=>typeof x==="number"),pick=(a,ok)=>{const g=grid(run(a)).flat();return plain(ok.map((o,i)=>o?g[i]:null))};
    const oneIf=args=>{const g=run(args[0]),t=test(val(args[1])),where=args[2]?run(args[2]):g;if(!isRef(g)||!isRef(where))throw new Later();const a=grid(g),b=args[2]?ctx.grid({sheet:where.sheet,r1:where.r1,c1:where.c1,r2:where.r1+a.length-1,c2:where.c1+a[0].length-1}):a,out=[];a.forEach((r,i)=>r.forEach((v,j)=>{if(t(v)&&typeof b[i][j]==="number")out.push(b[i][j])}));return out};
    const search=(x,l,kind)=>{if(kind===0){const t=typeof x==="string"&&/[*?]/.test(x)?test(x):null;return l.findIndex(v=>v!==null&&(t?t(v):typeof v===typeof x&&order(v,x)===0))}let best=-1;l.forEach((v,i)=>{if(v===null||typeof v!==typeof x)return;if(kind>0?order(v,x)<=0:order(v,x)>=0)best=i});return best};
    const day=a=>dateOf(Math.floor(num(val(a)))),months=(a,b,end)=>{const d=day(a),m=d.getUTCMonth()+Math.trunc(num(val(b))),y=d.getUTCFullYear()+Math.floor(m/12),k=((m%12)+12)%12,last=new Date(Date.UTC(y,k+1,0)).getUTCDate();return serialOf(y,k+1,end?last:Math.min(d.getUTCDate(),last))};
    const look=(args,turned)=>{const x=val(args[0]),g=grid(run(args[1])),k=Math.trunc(num(val(args[2])))-1,near=args[3]?yes(val(args[3])):true;if(isBad(x))throw x;const line=turned?g[0]:g.map(r=>r[0]),i=search(x,line,near?1:0);if(i<0)throw bad("#N/A");const v=turned?(g[k]||[])[i]:g[i][k];if(v===undefined)throw bad("#REF!");return v};
    const calm=(a,b,only)=>{let v;try{v=val(a)}catch(e){if(!isBad(e))throw e;v=e}return isBad(v)&&(!only||v.e==="#N/A")?val(b):v};
    const wantBad=a=>{try{const v=val(a);return isBad(v)?v:null}catch(e){if(isBad(e))return e;throw e}};
    const FN={SUM:a=>sum(nums(a)),AVERAGE:a=>{const l=need(nums(a));return sum(l)/l.length},MIN:a=>{const l=nums(a);return l.length?l.reduce((x,y)=>Math.min(x,y)):0},MAX:a=>{const l=nums(a);return l.length?l.reduce((x,y)=>Math.max(x,y)):0},PRODUCT:a=>nums(a).reduce((x,y)=>x*y,1),
      COUNT:a=>a.reduce((n,x)=>{const v=run(x);return n+(isRef(v)?plain(ctx.range(v)).length:typeof v==="number"?1:0)},0),COUNTA:a=>a.reduce((n,x)=>n+list(run(x)).filter(v=>v!==null).length,0),COUNTBLANK:a=>{const r=run(a[0]);return(Math.min(r.r2,ctx.last(r.sheet))-r.r1+1)*(r.c2-r.c1+1)-ctx.range(r).filter(v=>v!==null&&v!=="").length},
      MEDIAN:a=>{const l=need(nums(a)).sort((x,y)=>x-y),m=l.length>>1;return l.length%2?l[m]:(l[m-1]+l[m])/2},LARGE:a=>{const l=nums([a[0]]).sort((x,y)=>y-x),v=l[num(val(a[1]))-1];if(v===undefined)throw bad("#NUM!");return v},SMALL:a=>{const l=nums([a[0]]).sort((x,y)=>x-y),v=l[num(val(a[1]))-1];if(v===undefined)throw bad("#NUM!");return v},
      STDEV:a=>{const l=nums(a);if(l.length<2)throw bad("#DIV/0!");const m=sum(l)/l.length;return Math.sqrt(sum(l.map(x=>(x-m)**2))/(l.length-1))},
      IF:a=>yes(val(a[0]))?val(a[1]):a[2]?val(a[2]):false,IFERROR:a=>calm(a[0],a[1]),IFNA:a=>calm(a[0],a[1],true),AND:a=>a.every(x=>list(run(x)).filter(v=>typeof v!=="string"&&v!==null).every(yes)),OR:a=>a.some(x=>list(run(x)).filter(v=>typeof v!=="string"&&v!==null).some(yes)),NOT:a=>!yes(val(a[0])),TRUE:()=>true,FALSE:()=>false,
      IFS:a=>{for(let i=0;i<a.length;i+=2)if(yes(val(a[i])))return val(a[i+1]);throw bad("#N/A")},CHOOSE:a=>{const k=Math.trunc(num(val(a[0])));if(!a[k]||k<1)throw bad("#VALUE!");return val(a[k])},
      ROUND:a=>{const n=num(val(a[0])),d=Math.trunc(num(val(a[1])));return Math.sign(n)*round(Math.abs(n),d,Math.round)},ROUNDUP:a=>{const n=num(val(a[0]));return Math.sign(n)*round(Math.abs(n),num(val(a[1])),Math.ceil)},ROUNDDOWN:a=>{const n=num(val(a[0]));return Math.sign(n)*round(Math.abs(n),num(val(a[1])),Math.floor)},TRUNC:a=>{const n=num(val(a[0]));return Math.sign(n)*round(Math.abs(n),a[1]?num(val(a[1])):0,Math.floor)},INT:a=>Math.floor(num(val(a[0]))),ABS:a=>Math.abs(num(val(a[0]))),SIGN:a=>Math.sign(num(val(a[0]))),PI:()=>Math.PI,
      SQRT:a=>{const n=num(val(a[0]));if(n<0)throw bad("#NUM!");return Math.sqrt(n)},POWER:a=>num(val(a[0]))**num(val(a[1])),MOD:a=>{const x=num(val(a[0])),y=num(val(a[1]));if(!y)throw bad("#DIV/0!");return x-y*Math.floor(x/y)},EXP:a=>Math.exp(num(val(a[0]))),LN:a=>{const n=num(val(a[0]));if(n<=0)throw bad("#NUM!");return Math.log(n)},LOG10:a=>Math.log10(num(val(a[0]))),
      SUMIF:a=>sum(oneIf(a)),AVERAGEIF:a=>{const l=need(oneIf(a));return sum(l)/l.length},COUNTIF:a=>{const r=run(a[0]),t=test(val(a[1])),l=ctx.range(r);return l.filter(t).length+(t(null)?(Math.min(r.r2,ctx.last(r.sheet))-r.r1+1)*(r.c2-r.c1+1)-l.length:0)},SUMIFS:a=>sum(pick(a[0],many(a,1))),AVERAGEIFS:a=>{const l=need(pick(a[0],many(a,1)));return sum(l)/l.length},COUNTIFS:a=>many(a,0).filter(Boolean).length,
      SUMPRODUCT:a=>{isWhole=true;let g;try{g=a.map(x=>grid(run(x)).flat())}finally{isWhole=false}if(g.some(x=>x.length!==g[0].length))throw bad("#VALUE!");return sum(g[0].map((_,i)=>g.reduce((p,x)=>{if(isBad(x[i]))throw x[i];return p*(typeof x[i]==="number"?x[i]:0)},1)))},
      SUBTOTAL:a=>{const f=["AVERAGE","COUNT","COUNTA","MAX","MIN","PRODUCT","STDEV",,"SUM"][num(val(a[0]))%100-1],l=a.slice(1);if(!f||!l.every(x=>{const r=run(x);return isRef(r)&&ctx.isPlain(r)}))throw new Later();return FN[f](l)},
      PMT:a=>{const[r,n,p,f,t]=[0,1,2,3,4].map(i=>a[i]?num(val(a[i])):0);if(!n)throw bad("#NUM!");if(!r)return-(p+f)/n;const k=(1+r)**n;return-(p*k+f)*r/((k-1)*(t?1+r:1))},FV:a=>{const[r,n,m,p,t]=[0,1,2,3,4].map(i=>a[i]?num(val(a[i])):0),k=(1+r)**n;return r?-(p*k+m*(t?1+r:1)*(k-1)/r):-(p+m*n)},PV:a=>{const[r,n,m,f,t]=[0,1,2,3,4].map(i=>a[i]?num(val(a[i])):0),k=(1+r)**n;return r?-(f+m*(t?1+r:1)*(k-1)/r)/k:-(f+m*n)},
      VLOOKUP:a=>look(a,false),HLOOKUP:a=>look(a,true),MATCH:a=>{const i=search(val(a[0]),grid(run(a[1])).flat(),a[2]?num(val(a[2])):1);if(i<0)throw bad("#N/A");return i+1},
      INDEX:a=>{const r=run(a[0]);if(!isRef(r))throw new Later();let y=num(val(a[1])),x=a[2]?num(val(a[2])):0;if(!a[2]&&r.r1===r.r2){x=y;y=1}if(!y&&r.r1===r.r2)y=1;if(!x&&r.c1===r.c2)x=1;if(!x||!y)throw new Later();if(r.r1+y-1>r.r2||r.c1+x-1>r.c2)throw bad("#REF!");return ctx.cell(r.sheet,r.r1+y-1,r.c1+x-1)},
      XLOOKUP:a=>{if(a.length>4)throw new Later();const i=search(val(a[0]),grid(run(a[1])).flat(),0),r=run(a[2]);if(i<0){if(a[3])return val(a[3]);throw bad("#N/A")}if(r.r1!==r.r2&&r.c1!==r.c2)throw new Later();return grid(r).flat()[i]},
      CONCATENATE:a=>a.map(x=>str(val(x))).join(""),CONCAT:a=>a.flatMap(x=>list(run(x))).map(str).join(""),TEXTJOIN:a=>{const s=str(val(a[0])),skip=yes(val(a[1]));return a.slice(2).flatMap(x=>list(run(x))).map(str).filter(x=>!skip||x).join(s)},LEN:a=>str(val(a[0])).length,LEFT:a=>str(val(a[0])).slice(0,a[1]?num(val(a[1])):1),RIGHT:a=>{const s=str(val(a[0])),n=a[1]?num(val(a[1])):1;return n?s.slice(-n):""},MID:a=>{const s=num(val(a[1]))-1;return str(val(a[0])).slice(s,s+num(val(a[2])))},UPPER:a=>str(val(a[0])).toUpperCase(),LOWER:a=>str(val(a[0])).toLowerCase(),TRIM:a=>str(val(a[0])).trim().replace(/ +/g," "),REPT:a=>str(val(a[0])).repeat(num(val(a[1]))),
      SUBSTITUTE:a=>{if(a[3])throw new Later();const o=str(val(a[1]));return o?str(val(a[0])).split(o).join(str(val(a[2]))):str(val(a[0]))},FIND:a=>{const i=str(val(a[1])).indexOf(str(val(a[0])),a[2]?num(val(a[2]))-1:0);if(i<0)throw bad("#VALUE!");return i+1},VALUE:a=>num(val(a[0])),TEXT:a=>format(val(a[0]),str(val(a[1]))).text,
      DATE:a=>serialOf(num(val(a[0])),num(val(a[1])),num(val(a[2]))),YEAR:a=>day(a[0]).getUTCFullYear(),MONTH:a=>day(a[0]).getUTCMonth()+1,DAY:a=>day(a[0]).getUTCDate(),HOUR:a=>dateOf(num(val(a[0]))).getUTCHours(),MINUTE:a=>dateOf(num(val(a[0]))).getUTCMinutes(),TODAY:()=>{const d=new Date();return serialOf(d.getFullYear(),d.getMonth()+1,d.getDate())},NOW:()=>{const d=new Date();return serialOf(d.getFullYear(),d.getMonth()+1,d.getDate(),d.getHours(),d.getMinutes(),d.getSeconds())},WEEKDAY:a=>{const w=day(a[0]).getUTCDay(),k=a[1]?num(val(a[1])):1;if(k===1)return w+1;if(k===2)return(w+6)%7+1;throw new Later()},EDATE:a=>months(a[0],a[1]),EOMONTH:a=>months(a[0],a[1],true),DAYS:a=>Math.floor(num(val(a[0])))-Math.floor(num(val(a[1]))),
      ROW:a=>a[0]?run(a[0]).r1+1:ctx.r+1,COLUMN:a=>a[0]?run(a[0]).c1+1:ctx.c+1,ISBLANK:a=>val(a[0])===null,ISNUMBER:a=>!wantBad(a[0])&&typeof val(a[0])==="number",ISTEXT:a=>!wantBad(a[0])&&typeof val(a[0])==="string",ISERROR:a=>!!wantBad(a[0]),ISNA:a=>wantBad(a[0])?.e==="#N/A",NA:()=>{throw bad("#N/A")}};
    try{const v=one(run(tree));return v===null?0:v}catch(e){if(isBad(e))return e;if(e instanceof RangeError)throw new Later();throw e}};
})();

// --- Excel
const Sheets=(()=>{
  const KEY=(r,c)=>r*16384+c,INDEXED="000000 FFFFFF FF0000 00FF00 0000FF FFFF00 FF00FF 00FFFF 000000 FFFFFF FF0000 00FF00 0000FF FFFF00 FF00FF 00FFFF 800000 008000 000080 808000 800080 008080 C0C0C0 808080 9999FF 993366 FFFFCC CCFFFF 660066 FF8080 0066CC CCCCFF 000080 FF00FF FFFF00 00FFFF 800080 800000 008080 0000FF 00CCFF CCFFFF CCFFCC FFFF99 99CCFF FF99CC CC99FF FFCC99 3366FF 33CCCC 99CC00 FFCC00 FF9900 FF6600 666699 969696 003366 339966 003300 333300 993300 993366 333399 333333".split(" ");
  let pack,book,bookPath,ns,sheets=[],now=0,strings=[],xfs=[],formats=new Map(),styleDoc=null,stylePath,theme,names,is1904=false,grid,line,undo=[],redo=[],restyled=new Map(),hasNewStyle=false,hasNewFormula=false,zoom=1.15,memo=new Map(),isSettled=false,hasClock=false,tables=[];
  const order="lt1 dk1 lt2 dk2 accent1 accent2 accent3 accent4 accent5 accent6 hlink folHlink".split(" ");
  const colour=n=>{if(!n)return null;const t=+(att(n,"tint")||0);let h=att(n,"rgb");if(h)h=h.slice(-6);else if(att(n,"theme")!==null)h=theme[order[+att(n,"theme")]];else if(att(n,"indexed")!==null)h=INDEXED[+att(n,"indexed")];if(!h)return null;return t?shade(h,[["tintX",t]]):h};
  const mk=(d,n,a={})=>{const e=d.createElementNS(d.documentElement.namespaceURI,(d.documentElement.prefix?d.documentElement.prefix+":":"")+n);for(const[k,v]of Object.entries(a))e.setAttribute(k,v);return e};
  function readStyles(){
    const root=styleDoc&&styleDoc.documentElement;if(!root){xfs=[{}];return}formats=new Map(Object.entries(FORMATS).map(([k,v])=>[+k,v]));for(const n of kids(kid(root,"numFmts"),"numFmt"))formats.set(+att(n,"numFmtId"),att(n,"formatCode"));xfs=kids(kid(root,"cellXfs"),"xf").map(styleFrom)}
  function styleFrom(x){
    const root=styleDoc.documentElement,f=kids(kid(root,"fonts"),"font")[+att(x,"fontId")||0],fl=way(kids(kid(root,"fills"),"fill")[+att(x,"fillId")||0],"patternFill"),b=kids(kid(root,"borders"),"border")[+att(x,"borderId")||0],a=kid(x,"alignment"),id=+att(x,"numFmtId")||0,on=n=>!!n&&!/^(0|false)$/.test(att(n,"val")||"");
    const side=n=>{const s=kid(b,n);return s&&att(s,"style")&&att(s,"style")!=="none"?{w:/thick/.test(att(s,"style"))?2:1,c:colour(kid(s,"color"))||"000000"}:null};
    return{x,b:on(kid(f,"b")),i:on(kid(f,"i")),u:!!kid(f,"u")&&att(kid(f,"u"),"val")!=="none",s:on(kid(f,"strike")),c:colour(kid(f,"color")),sz:+(att(kid(f,"sz"),"val")||11),fill:fl&&!["none",null].includes(att(fl,"patternType"))?colour(kid(fl,"fgColor"))||(att(fl,"patternType")==="solid"?null:"d9d9d9"):null,
      format:id===14?"DATE":formats.get(id)||"General",isDate:id===14||isDateFormat(formats.get(id)),al:att(a,"horizontal"),va:att(a,"vertical"),wrap:/^(1|true)$/.test(att(a,"wrapText")||""),top:side("top"),bottom:side("bottom"),left:side("left"),right:side("right")}}
  // The same look with something changed.
  function restyle(s,change){
    const key=s+JSON.stringify(change);if(restyled.has(key))return restyled.get(key);if(!styleDoc)return s;const root=styleDoc.documentElement,x=xfs[s]?.x?xfs[s].x.cloneNode(true):mk(styleDoc,"xf",{numFmtId:0,fontId:0,fillId:0,borderId:0});
    const add=(list,item)=>{const l=kid(root,list);l.append(item);l.setAttribute("count",l.childElementCount);return l.childElementCount-1};
    if(change.b!==undefined||change.i!==undefined||change.c!==undefined){const ORDER="b i strike condense extend outline shadow u vertAlign sz color name family charset scheme".split(" "),f=kids(kid(root,"fonts"),"font")[+att(x,"fontId")||0].cloneNode(true),put=(n,a)=>{kid(f,n)?.remove();if(a){const e=mk(styleDoc,n,a);if([...f.children].every(c=>ORDER.includes(c.localName)))place(f,e,ORDER);else f.prepend(e)}};if(change.b!==undefined)put("b",change.b?{}:null);if(change.i!==undefined)put("i",change.i?{}:null);if(change.c!==undefined)put("color",change.c?{rgb:"FF"+change.c}:null);x.setAttribute("fontId",add("fonts",f));x.setAttribute("applyFont",1)}
    if(change.fill!==undefined){if(change.fill){const f=mk(styleDoc,"fill"),p=mk(styleDoc,"patternFill",{patternType:"solid"});p.append(mk(styleDoc,"fgColor",{rgb:"FF"+change.fill}),mk(styleDoc,"bgColor",{indexed:64}));f.append(p);x.setAttribute("fillId",add("fills",f))}else x.setAttribute("fillId",0);x.setAttribute("applyFill",1)}
    if(change.al){let a=kid(x,"alignment");if(!a){a=mk(styleDoc,"alignment");x.prepend(a)}a.setAttribute("horizontal",change.al);x.setAttribute("applyAlignment",1)}
    if(change.num!==undefined){x.setAttribute("numFmtId",change.num);x.setAttribute("applyNumberFormat",1)}
    const n=add("cellXfs",x);xfs.push(styleFrom(x));hasNewStyle=true;restyled.set(key,n);return n}
  const joined=n=>{let s="";for(const c of n.children)if(c.localName==="t")s+=c.textContent;else if(c.localName==="r")s+=kid(c,"t")?.textContent||"";return s.replace(/_x([0-9A-F]{4})_/g,(_,h)=>String.fromCharCode(parseInt(h,16)))};
  async function load(s){
    if(s.cells)return;s.doc=await pack.xml(s.path);const root=s.doc.documentElement;s.cells=new Map();s.formulas=new Set();s.groups=new Map();s.edited=new Set();s.locked=new Set();s.heads=new Set();s.maxR=0;s.maxC=0;if(root.localName!=="worksheet"){s.isOther=true;return}
    let r=-1;for(const row of kid(root,"sheetData")?.children||[]){r=att(row,"r")?att(row,"r")-1:r+1;let c=-1;
      for(const n of row.children){if(n.localName!=="c")continue;const m=REF.exec(n.getAttribute("r")||"");c=m?numberOf(m[2]):c+1;const cell={s:+(n.getAttribute("s")||0),v:null,f:null};let vn=null,fn=null,is=null;for(const k of n.children)if(k.localName==="v")vn=k;else if(k.localName==="f")fn=k;else if(k.localName==="is")is=k;
        const t=n.getAttribute("t"),raw=vn?vn.textContent:null;if(t==="inlineStr")cell.v=is?joined(is):"";else if(raw!==null)cell.v=t==="s"?strings[+raw]??"":t==="str"?raw:t==="b"?raw==="1":t==="e"?bad(raw):t==="d"?raw:+raw;
        const key=KEY(r,c);if(fn){const k=fn.getAttribute("t"),si=fn.getAttribute("si");
          if(k==="shared"){if(!s.groups.has(si))s.groups.set(si,{r,c,f:null,keys:[]});const g=s.groups.get(si);if(fn.textContent){g.f=fn.textContent;g.r=r;g.c=c}g.keys.push(key);cell.f=g.f?shift(g.f,r-g.r,c-g.c):null}
          else{cell.f=fn.textContent||null;if(k==="array"||k==="dataTable"){const[a,b]=(fn.getAttribute("ref")||n.getAttribute("r")).split(":").map(x=>REF.exec(x));const z=b||a;for(let i=a[4]-1;i<z[4];i++)for(let j=numberOf(a[2]);j<=numberOf(z[2]);j++)s.locked.add(KEY(i,j));cell.array=true}}
          if(cell.f){s.formulas.add(key);if(/\b(TODAY|NOW)\(/i.test(cell.f))hasClock=true}}
        if(cell.v!==null||cell.f||cell.s){s.cells.set(key,cell);if(cell.v!==null||cell.f||xfs[cell.s]?.fill||xfs[cell.s]?.bottom){s.maxR=Math.max(s.maxR,r);s.maxC=Math.max(s.maxC,c)}}}}
    const fp=kid(root,"sheetFormatPr"),base=att(fp,"defaultColWidth"),px=w=>Math.round(w*7+5);s.width=new Map();s.wide=base?px(+base):64;for(const c of kids(kid(root,"cols"),"col"))for(let i=att(c,"min")-1;i<Math.min(att(c,"max"),400);i++)s.width.set(i,/^(1|true)$/.test(att(c,"hidden")||"")?0:px(+(att(c,"width")||9)));
    s.high=(+(att(fp,"defaultRowHeight")||15))*4/3;s.height=new Map();let i=-1;for(const row of kid(root,"sheetData")?.children||[]){i=att(row,"r")?att(row,"r")-1:i+1;if(/^(1|true)$/.test(att(row,"hidden")||""))s.height.set(i,0);else if(att(row,"ht"))s.height.set(i,att(row,"ht")*4/3)}
    const view=way(root,"sheetViews","sheetView");s.rtl=/^(1|true)$/.test(att(view,"rightToLeft")||"");s.bare=/^(0|false)$/.test(att(view,"showGridLines")||"");s.noZero=/^(0|false)$/.test(att(view,"showZeros")||"");
    for(const l of(await pack.rels(s.path)).values())if(l.type==="table"){const t=(await pack.xml(l.path))?.documentElement,[a,b]=(att(t,"ref")||"").split(":").map(x=>REF.exec(x));if(!a||!b)continue;
      const has=(k,d)=>+(att(t,k)??d)>0,x={sheet:s,name:(att(t,"displayName")||"").toLowerCase(),r1:a[4]-1,c1:numberOf(a[2]),r2:b[4]-1,c2:numberOf(b[2]),head:has("headerRowCount",1),total:has("totalsRowCount",0),columns:kids(kid(t,"tableColumns"),"tableColumn").map(n=>(att(n,"name")||"").replace(/_x([0-9A-F]{4})_/g,(_,h)=>String.fromCharCode(parseInt(h,16))).toLowerCase())};tables.push(x);
      // Excel does not open a table whose headings are not those it knows.
      if(x.head)for(let c=x.c1;c<=x.c2;c++){s.locked.add(KEY(x.r1,c));s.heads.add(KEY(x.r1,c))}}
    s.merges=kids(kid(root,"mergeCells"),"mergeCell").map(m=>{const[a,b]=(att(m,"ref")||"").split(":").map(x=>REF.exec(x));return a&&b?{r1:a[4]-1,c1:numberOf(a[2]),r2:b[4]-1,c2:numberOf(b[2])}:null}).filter(Boolean);for(const m of s.merges){s.maxR=Math.max(s.maxR,m.r2);s.maxC=Math.max(s.maxC,m.c2)}}
  // --- values after a change
  const sheetBy=(n,s)=>{if(n===null)return s;const x=sheets.find(x=>x.name.toLowerCase()===n.toLowerCase());if(!x||!x.cells||x.isOther)throw new Later();return x};
  // Names of tables and their columns, as the cells they stand for.
  function unnamed(f,s,key){
    if(!f.includes("["))return f;const r=Math.floor(key/16384);let out="",i=0;
    while(i<f.length){
      const q=f[i];if(q==='"'||q==="'"){let e=i+1;while(e<f.length&&!(f[e]===q&&f[e+1]!==q))e+=f[e]===q?2:1;out+=f.slice(i,e+1);i=e+1;continue}
      if(q!=="["){out+=q;i++;continue}
      let e=i,deep=0;do{if(f[e]==="'")e++;else if(f[e]==="[")deep++;else if(f[e]==="]")deep--;e++}while(deep&&e<f.length);if(deep)throw new Later();
      const name=(/[\w.\\\u0080-\uffff]*$/.exec(out)||[""])[0];out=out.slice(0,out.length-name.length);
      const t=name?tables.find(t=>t.name===name.toLowerCase()):tables.find(t=>t.sheet===s&&r>=t.r1&&r<=t.r2&&key%16384>=t.c1&&key%16384<=t.c2);if(!t)throw new Later();
      let inner=f.slice(i+1,e-1).trim(),isHere=false;const parts=[],plain=x=>x.replace(/'(.)/g,"$1").trim();if(inner[0]==="@"){isHere=true;inner=inner.slice(1)}
      if(inner[0]==="[")for(const m of inner.matchAll(/\[((?:'.|[^\]])*)\]\s*([:,]?)/g))parts.push([plain(m[1]),m[2]]);else if(inner)parts.push([plain(inner),""]);
      let c1=null,c2=null,isRange=false;const where=new Set();for(const[p,next]of parts){if(p[0]==="#")where.add(p.toLowerCase());else{const c=t.columns.indexOf(p.toLowerCase());if(c<0)throw new Later();if(c1===null)c1=c;else if(!isRange)throw new Later();c2=c}isRange=next===":"}
      const top=t.r1+(t.head?1:0),end=t.r2-(t.total?1:0);let a=top,z=end;if(isHere||where.has("#this row")){if(r<top||r>end)throw new Later();a=z=r}else if(where.size){a=1/0;z=-1;for(const w of where){const[x,y]={"#all":[t.r1,t.r2],"#data":[top,end],"#headers":t.head?[t.r1,t.r1]:[],"#totals":t.total?[t.r2,t.r2]:[]}[w]||[];if(x===undefined)throw new Later();a=Math.min(a,x);z=Math.max(z,y)}}
      const cell=(y,x)=>letters(t.c1+x)+(y+1);out+=(t.sheet===s?"":"'"+t.sheet.name.replace(/'/g,"''")+"'!")+cell(a,c1??0)+":"+cell(z,c2??t.columns.length-1);i=e}
    return out}
  const treeOf=(c,s,key)=>{if(c.tree===undefined)try{c.tree=parse(unnamed(c.f,s,key),names)}catch(e){c.tree=null}return c.tree};
  // What has to do with something that was changed: found in rounds down and up
  // through the sheets, because one formula may rest on thousands of others.
  function settle(){
    isSettled=true;const all=[];for(const s of sheets)s.dirty=new Map();if(!hasClock&&!sheets.some(s=>s.edited&&s.edited.size))return;
    const mark=(s,key)=>{const c=key%16384,r=Math.floor(key/16384);let d=s.dirty.get(c);if(!d)s.dirty.set(c,d={rows:new Set(),from:r,to:r});d.rows.add(r);if(r<d.from)d.from=r;if(r>d.to)d.to=r};
    const touches=(d,a,z)=>{if(!d||d.to<a||d.from>z)return false;if(d.from>=a||d.to<=z)return true;if(z-a<d.rows.size){for(let r=a;r<=z;r++)if(d.rows.has(r))return true}else for(const r of d.rows)if(r>=a&&r<=z)return true;return false};
    for(const s of sheets){if(!s.cells)continue;for(const k of s.edited)mark(s,k);
      for(const k of[...s.formulas].sort((a,b)=>a-b)){const c=s.cells.get(k),tree=treeOf(c,s,k);
        if(c.needs===undefined){c.needs=[];const walk=n=>{if(!Array.isArray(n))return;if(n[0]==="ref"){let o=null;try{o=sheetBy(n[1],s)}catch{}if(o)c.needs.push([o,n[2],n[3],n[4],n[5]]);return}if(n[0]==="f"&&/^(TODAY|NOW)$/.test(n[1]))c.isClock=true;n.forEach(walk)};walk(tree)}
        if(!tree||c.isClock)mark(s,k);else if(!s.edited.has(k))all.push([s,k,c.needs])}}
    let open=all,more=true;while(more&&open.length){more=false;const left=[];for(const x of open){const hit=x[2].some(([o,r1,c1,r2,c2])=>{if(c2-c1<o.dirty.size){for(let c=c1;c<=c2;c++)if(touches(o.dirty.get(c),r1,r2))return true;return false}for(const[c,d]of o.dirty)if(c>=c1&&c<=c2&&touches(d,r1,r2))return true;return false});if(hit){mark(x[0],x[1]);more=true}else left.push(x)}open=left.reverse()}
    for(const s of sheets)if(s.cells)for(const k of[...s.formulas].sort((a,b)=>a-b))if(touched(s,k))valueOr(s,k)}
  function touched(s,key){if(!isSettled)settle();const d=s.dirty.get(key%16384);return!!d&&d.rows.has(Math.floor(key/16384))}
  function value(s,key){
    const c=s.cells.get(key);if(!c)return null;if(!c.f||!touched(s,key))return c.v;const id=s.at+"/"+key;if(memo.has(id)){const v=memo.get(id);if(v instanceof Later)throw v;return v}memo.set(id,new Later());
    const tree=treeOf(c,s,key);if(!tree||c.array)throw memo.get(id);
    const get=(o,r,x)=>value(o,KEY(r,x));
    const v=Sum(tree,{r:Math.floor(key/16384),c:key%16384,last:n=>sheetBy(n,s).maxR,isPlain(a){const o=sheetBy(a.sheet,s);for(let r=a.r1;r<=Math.min(a.r2,o.maxR);r++){if(o.height.get(r)===0)return false;for(let x=a.c1;x<=a.c2;x++)if(/SUBTOTAL\(/i.test(o.cells.get(KEY(r,x))?.f||""))return false}return true},cell:(n,r,x)=>get(sheetBy(n,s),r,x),range(a){const o=sheetBy(a.sheet,s),out=[];if((Math.min(a.r2,o.maxR)-a.r1+1)*(Math.min(a.c2,o.maxC)-a.c1+1)>3e5)throw new Later();for(let r=a.r1;r<=Math.min(a.r2,o.maxR);r++)for(let x=a.c1;x<=Math.min(a.c2,o.maxC);x++)if(o.cells.has(KEY(r,x)))out.push(get(o,r,x));return out},grid(a){const o=sheetBy(a.sheet,s),out=[],r2=Math.max(a.r1,Math.min(a.r2,o.maxR));if((r2-a.r1+1)*(a.c2-a.c1+1)>3e5)throw new Later();for(let r=a.r1;r<=r2;r++){const l=[];for(let x=a.c1;x<=a.c2;x++)l.push(get(o,r,x));out.push(l)}return out}});
    memo.set(id,v);return v}
  const valueOr=(s,key)=>{try{return{v:value(s,key)}}catch(e){if(!(e instanceof Later))console.error(e);return{later:true}}};
  // --- what the line above shows, and what it means when it is typed
  const shortDate=n=>new Intl.DateTimeFormat((navigator.language||"en")+"-u-nu-latn-ca-gregory",{timeZone:"UTC"}).format(dateOf(n));
  const iso=n=>{const d=dateOf(n+(is1904?1462:0)),day=`${d.getUTCFullYear()}-${pad(d.getUTCMonth()+1)}-${pad(d.getUTCDate())}`,time=`${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}${d.getUTCSeconds()?":"+pad(d.getUTCSeconds()):""}`;return n%1===0?day:n<1?time:day+" "+time};
  function typedText(c){if(!c)return"";if(c.f)return"="+c.f;const v=c.v,x=xfs[c.s]||{};if(v===null)return"";if(isBad(v))return v.e;if(typeof v==="boolean")return v?"TRUE":"FALSE";if(typeof v==="number"){if(x.isDate&&v>=0&&v<2958466)return iso(v);if(/%/.test(bare(x.format||"")))return+(v*100).toPrecision(15)+"%";return String(v)}return/^[=']/.test(v)||(v.trim()!==""&&typeof meant(v,{}).v!=="string")?"'"+v:v}
  function meant(text,x){
    if(text[0]==="'")return{v:text.slice(1)};const t=text.trim().replace(/[٠-٩]/g,d=>"٠١٢٣٤٥٦٧٨٩".indexOf(d)).replace(/٫/g,".").replace(/٬/g,",").replace(/٪/g,"%");if(t==="")return{v:null};if(t[0]==="="&&t.length>1)return{f:text.trim().slice(1)};
    if(/^true$/i.test(t))return{v:true};if(/^false$/i.test(t))return{v:false};if(/^[+-]?(\d+|\d{1,3}(,\d{3})+)?(\.\d*)?([eE][+-]?\d+)?%?$/.test(t)&&/\d/.test(t)){const n=Number(t.replace(/[,%]/g,""));if(!isNaN(n))return t.endsWith("%")?{v:n/100,num:/%/.test(bare(x.format||""))?undefined:t.includes(".")?10:9}:{v:/%/.test(bare(x.format||""))&&Math.abs(n)>=1?n/100:n}}
    let m=/^(\d{4})[-\/](\d{1,2})[-\/](\d{1,2})(?:[ T](\d{1,2}):(\d\d)(?::(\d\d))?)?$/.exec(t),p=m&&[m[1],m[2],m[3],m[4],m[5],m[6]];if(!m&&(m=/^(\d{1,2})[-\/](\d{1,2})[-\/](\d{4})$/.exec(t)))p=[m[3],m[2],m[1]];
    if(p){p=p.map(n=>+(n||0));if(p[1]>=1&&p[1]<=12&&p[2]>=1&&p[2]<=31)return{v:serialOf(...p)-(is1904?1462:0),num:x.isDate?undefined:p[3]||p[4]?22:14}}m=/^(\d{1,2}):(\d\d)(?::(\d\d))?$/.exec(t);if(m)return{v:(+m[1]*3600+ +m[2]*60+ +(m[3]||0))/86400,num:x.isDate?undefined:20};
    return{v:text}}
  function put(s,key,cell){
    const old=s.cells.get(key)||null;if(cell)s.cells.set(key,cell);else s.cells.delete(key);if(cell&&cell.f)s.formulas.add(key);else s.formulas.delete(key);if((old&&old.f)!==(cell&&cell.f))hasNewFormula=true;s.edited.add(key);memo.clear();isSettled=false;if(cell){const r=Math.floor(key/16384),c=key%16384;s.maxR=Math.max(s.maxR,r);s.maxC=Math.max(s.maxC,c)}return old}
  function change(key,cell){const s=sheets[now],old=put(s,key,cell);undo.push({s:now,key,old,cell});redo=[];edited();grid&&refresh()}
  function typed(spot,text){const s=sheets[now],key=KEY(spot.r,spot.c),old=s.cells.get(key),st=old?old.s:styleFor(s,spot),m=meant(text,xfs[st]||{});change(key,{s:m.num!==undefined?restyle(st,{num:m.num}):st,v:m.v??null,f:m.f||null})}
  // A new cell looks like those above it when they all look the same, as in
  // Excel, and like its column otherwise.
  const styleFor=(s,{r,c})=>{const above=[1,2,3].map(n=>s.cells.get(KEY(r-n,c)));if(above.every(x=>x&&(x.v!==null||x.f)&&x.s===above[0].s))return above[0].s;for(const col of kids(kid(s.doc.documentElement,"cols"),"col"))if(att(col,"min")-1<=c&&att(col,"max")-1>=c)return+(att(col,"style")||0);return 0};
  const dress=what=>{if(!grid.now||!F.change)return;line.commit();const s=sheets[now],k=KEY(grid.now.r,grid.now.c),c=s.cells.get(k)||{s:0,v:null,f:null};if(s.locked.has(k)&&!s.heads.has(k)){toast(T.arrayCell);return}change(k,{...c,s:restyle(c.s,what)});bar()};
  function step(from,to,back){const u=from.pop();if(!u)return;to.push(u);const old=sheets[u.s].cells.get(u.key);put(sheets[u.s],u.key,back?u.old:u.cell);F.edits++;F.dirty=true;guard();if(u.s!==now)show(u.s);grid.select(Math.floor(u.key/16384),u.key%16384);void old;refresh()}
  // --- the page
  function shown(s,r,c){
    const key=KEY(r,c),cell=s.cells.get(key);if(!cell)return null;const x=xfs[cell.s]||{},v=valueOr(s,key),css=[];let text="",tint=x.c;
    if(v.later)text="⟳";else{const o=x.format==="DATE"&&typeof v.v==="number"?{text:shortDate(v.v+(is1904?1462:0))}:v.v===0&&s.noZero?{text:""}:format(v.v,x.format,is1904);text=o.text;if(o.colour)tint=o.colour}
    const isNum=typeof v.v==="number"&&!v.later,al=x.al&&!["general","fill"].includes(x.al)?x.al:isNum?"far":typeof v.v==="boolean"||isBad(v.v)?"center":"near",side={near:s.rtl?"right":"left",far:s.rtl?"left":"right",center:"center",centerContinuous:"center",distributed:"center",justify:"justify",left:"left",right:"right"}[al];css.push("text-align:"+side);
    if(x.b)css.push("font-weight:700");if(x.i)css.push("font-style:italic");if(x.u||x.s)css.push("text-decoration:"+[x.u&&"underline",x.s&&"line-through"].filter(Boolean).join(" "));
    // On a dark page, cells with a colour of their own stay as they are on paper.
    if(x.fill)css.push(`background:#${x.fill}`,`color:#${tint||"000000"}`);else if(tint&&!/^(000000|ffffff)$/i.test(tint))css.push(`color:#${tint}`);
    if(x.sz&&x.sz!==11)css.push(`font-size:${(x.sz*4/3*grid.zoom*.95).toFixed(1)}px`);css.push("align-items:"+({top:"flex-start",center:"center",justify:"center",distributed:"center"}[x.va]||"flex-end"));const edge=(k,b)=>b&&css.push(`border-${k}:${b.w}px solid #${b.c==="000000"?"777777":b.c}`);edge(s.rtl?"left":"right",s.rtl?x.left:x.right);edge("bottom",x.bottom);if(x.top&&!xfs[s.cells.get(KEY(r-1,c))?.s]?.bottom)css.push("box-shadow:inset 0 1px 0 #777");
    return{text:x.wrap?text:text.replace(/\n/g," "),style:css.join(";"),cls:(x.wrap?"full":"")+(s.bare&&!x.fill?" bare":"")+(v.later?" empty":""),spill:typeof v.v==="string"&&!x.wrap&&(al==="near"||al===(s.rtl?"right":"left"))}}
  const refresh=()=>{grid.draw(true);if(grid.now)tell(grid.now.r,grid.now.c)};
  function tell(r,c){const s=sheets[now],key=KEY(r,c),cell=s.cells.get(key);line.show({r,c},letters(c)+(r+1),typedText(cell),F.change&&!s.locked.has(key));bar()}
  function bar(){
    if(!F.change)return;const s=sheets[now],n=grid&&grid.now,x=n&&xfs[s.cells.get(KEY(n.r,n.c))?.s||0]||{},left=$("bar").scrollLeft,b=(k,d,t)=>{const e=tool(d,t,()=>dress({[k]:!x[k]}),!!x[k]);e.disabled=!n;return e},al=(v,d,t)=>{const e=tool(d,t,()=>dress({al:v}),x.al===v);e.disabled=!n;return e};
    $("bar").replaceChildren(b("b",I.bold,T.bold),b("i",I.italic,T.italic),tool(I.colour,T.colour,()=>n&&pickColour(T.colour,COLOURS,c=>dress({c}))),tool(I.fill,T.fill,()=>n&&pickColour(T.fill,FILLS,fill=>dress({fill}))),gap(),al("left",I.left,T.start),al("center",I.centre,T.centre),al("right",I.right,T.end));$("bar").scrollLeft=left}
  async function show(i){
    if(line)line.hide();now=i;const s=sheets[i];foot();try{await load(s)}catch(x){toast(x.message);return}if(now!==i)return;
    if(s.isOther){grid=null;$("work").replaceChildren(el("p","tell note",T.notNow));return}
    const spot=s.spot;line=cellLine(typed);line.onMove=(p,m)=>{grid.select(p.r+(m===1?1:0),p.c+(m===2?1:m===-2?-1:0));line.focus()};
    grid=new Grid({rows:Math.min(1048576,Math.max(40,s.maxR+30)),cols:Math.min(16384,Math.max(10,s.maxC+6)),zoom,rtl:s.rtl,merges:s.merges,side:Math.max(38,String(s.maxR+30).length*8+14),top:26,width:c=>s.width.get(c)??s.wide,height:r=>s.height.get(r)??s.high,head:letters,cell:(r,c)=>shown(s,r,c),onTap:(r,c)=>{s.spot={r,c};tell(r,c);if(s.heads.has(KEY(r,c)))toast(T.headCell);else if(s.locked.has(KEY(r,c)))toast(T.arrayCell);else if(valueOr(s,KEY(r,c)).later)toast(T.formulaLater)}});
    $("work").replaceChildren(line.box,grid.box);grid.draw(true);if(spot)grid.select(spot.r,spot.c);bar()}
  function foot(){
    const f=$("foot");f.className="tabs";f.replaceChildren(...sheets.map((s,i)=>{if(s.isHidden)return"";const b=el("button","",el("bdi","",s.name));b.setAttribute("aria-selected",i===now);b.onclick=()=>show(i);return b}).filter(Boolean),gap(),tool(I.smaller,T.smaller,()=>{grid&&grid.scale(-.1);zoom=grid?grid.zoom:zoom}),tool(I.larger,T.larger,()=>{grid&&grid.scale(.1);zoom=grid?grid.zoom:zoom}));f.querySelector("[aria-selected=true]")?.scrollIntoView({block:"nearest",inline:"nearest"})}
  async function open(data){
    pack=await Package.open(data);bookPath=await pack.main();book=await pack.xml(bookPath);const root=book.documentElement;ns=root.namespaceURI;if(root.localName!=="workbook")throw new Refused(T.locked);const links=await pack.rels(bookPath),of=t=>[...links.values()].find(l=>l.type===t)?.path;
    theme=themeColours(of("theme")?await pack.xml(of("theme")):null);stylePath=of("styles");styleDoc=stylePath?await pack.xml(stylePath):null;readStyles();is1904=/^(1|true)$/.test(att(kid(root,"workbookPr"),"date1904")||"");
    strings=of("sharedStrings")?kids((await pack.xml(of("sharedStrings"))).documentElement,"si").map(joined):[];names=new Map(kids(kid(root,"definedNames"),"definedName").filter(n=>att(n,"localSheetId")===null).map(n=>[att(n,"name").toLowerCase(),n.textContent]));
    sheets=kids(kid(root,"sheets"),"sheet").map((n,i)=>({at:i,name:att(n,"name"),path:links.get(att(n,"id"))?.path,isHidden:/hidden/i.test(att(n,"state")||"")}));undo=[];redo=[];memo.clear();isSettled=false;hasClock=false;tables=[];
    // All of them, so that sums across sheets are right, unless it takes too long.
    const sizes=sheets.map(s=>pack.entry(s.path)?.size||0);if(Math.max(...sizes)>1.2e8)throw new Refused(T.large);if(sizes.reduce((a,b)=>a+b,0)<2.5e7)for(const s of sheets)await load(s);
    const first=+(att(way(root,"bookViews","workbookView"),"activeTab")||0);await show(sheets[first]&&!sheets[first].isHidden?first:Math.max(0,sheets.findIndex(s=>!s.isHidden)))}
  // --- back to XML
  function write(s){
    const d=s.doc,root=d.documentElement,data=kid(root,"sheetData"),keys=new Set(s.edited);for(const g of s.groups.values())if(g.keys.some(k=>s.edited.has(k)))g.keys.forEach(k=>keys.add(k));
    const values=new Set();for(const k of s.formulas)if(!keys.has(k)&&touched(s,k))values.add(k);if(!keys.size&&!values.size)return false;
    const rows=new Map();let n=-1;for(const r of data.children){n=att(r,"r")?att(r,"r")-1:n+1;rows.set(n,r)}let sorted=[...rows.keys()].sort((a,b)=>a-b);
    for(const key of[...keys,...values]){
      const r=Math.floor(key/16384),c=key%16384,name=letters(c)+(r+1),cell=s.cells.get(key);let row=rows.get(r);
      if(!row){if(!cell)continue;row=mk(d,"row",{r:r+1});const next=sorted.find(x=>x>r);data.insertBefore(row,next===undefined?null:rows.get(next));rows.set(r,row);sorted.push(r);sorted.sort((a,b)=>a-b)}
      let node=null,after=null,at=-1;for(const x of row.children){if(x.localName!=="c")continue;const m=REF.exec(x.getAttribute("r")||"");at=m?numberOf(m[2]):at+1;if(at===c){node=x;break}if(at>c){after=x;break}}
      if(!cell){node?.remove();continue}if(!node){node=mk(d,"c",{r:name});row.insertBefore(node,after);row.removeAttribute("spans")}
      const v=cell.f?valueOr(s,key):{v:cell.v};
      if(values.has(key)){for(const x of[...node.children])if(x.localName==="v"||x.localName==="is")x.remove()}else node.replaceChildren();
      node.removeAttribute("t");if(cell.s)node.setAttribute("s",cell.s);else node.removeAttribute("s");
      if(cell.f&&!values.has(key)){const f=mk(d,"f");f.textContent=cell.f;node.append(f)}
      if(v.later||v.v===null||v.v===undefined)continue;
      if(typeof v.v==="string"&&!cell.f){const is=mk(d,"is"),t=mk(d,"t");t.textContent=v.v.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g,"");t.setAttributeNS("http://www.w3.org/XML/1998/namespace","xml:space","preserve");is.append(t);node.append(is);node.setAttribute("t","inlineStr");continue}
      const e=mk(d,"v");e.textContent=typeof v.v==="boolean"?+v.v:isBad(v.v)?v.v.e:v.v;if(typeof v.v==="string")node.setAttribute("t","str");else if(typeof v.v==="boolean")node.setAttribute("t","b");else if(isBad(v.v))node.setAttribute("t","e");node.append(e)}
    const dim=kid(root,"dimension");if(dim){let r1=1/0,c1=1/0,r2=0,c2=0;for(const k of s.cells.keys()){const r=Math.floor(k/16384),c=k%16384;r1=Math.min(r1,r);r2=Math.max(r2,r);c1=Math.min(c1,c);c2=Math.max(c2,c)}if(r1<1/0)dim.setAttribute("ref",letters(c1)+(r1+1)+(r1===r2&&c1===c2?"":":"+letters(c2)+(r2+1)))}
    return true}
  return{open,
    async pack(){
      line&&line.commit();for(const s of sheets)if(s.cells&&!s.isOther&&write(s))pack.putXml(s.path);if(hasNewStyle){const x=kid(styleDoc.documentElement,"cellXfs");x.setAttribute("count",x.childElementCount);pack.putXml(stylePath)}
      // Excel works everything out again when it opens the file.
      const root=book.documentElement;let c=kid(root,"calcPr");if(!c){c=mk(book,"calcPr");const before=["oleSize","customWorkbookViews","pivotCaches","smartTagPr","smartTagTypes","webPublishing","fileRecoveryPr","webPublishObjects","extLst"];root.insertBefore(c,[...root.children].find(x=>before.includes(x.localName))||null)}c.setAttribute("fullCalcOnLoad","1");pack.putXml(bookPath);
      if(hasNewFormula){const links=await pack.rels(bookPath),l=[...links.entries()].find(([,l])=>l.type==="calcChain");if(l){const cut=bookPath.lastIndexOf("/")+1,rel=bookPath.slice(0,cut)+"_rels/"+bookPath.slice(cut)+".rels",d=await pack.xml(rel);[...d.documentElement.children].find(r=>att(r,"Id")===l[0])?.remove();pack.putXml(rel);const types=await pack.xml("[Content_Types].xml");[...types.documentElement.children].find(t=>(att(t,"PartName")||"").toLowerCase()==="/"+l[1].path.toLowerCase())?.remove();pack.putXml("[Content_Types].xml");pack.remove(l[1].path)}}
      return pack.write()},
    canUndo:()=>undo.length>0,canRedo:()=>redo.length>0,undo(){line.commit();step(undo,redo,true)},redo:()=>step(redo,undo,false),menu:()=>[act(I.words,T.asText,()=>F.dirty?askToLeave():asText())]};
})();
