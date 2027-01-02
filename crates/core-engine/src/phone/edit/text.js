// --- a table of any size, of which only what is visible is drawn
class Grid{
  constructor(o){
    Object.assign(this,{side:46,top:30,zoom:1,merges:[]},o);this.now=null;this.box=el("div","grid");this.box.dir=this.rtl?"rtl":"ltr";
    this.all=el("div","all");this.heads=el("div","fix");this.sides=el("div","fixSide");this.cells=el("div");this.all.append(this.heads,this.sides,this.cells);this.box.append(this.all);
    this.box.addEventListener("scroll",()=>{if(!this.waiting){this.waiting=true;requestAnimationFrame(()=>{this.waiting=false;this.draw()})}},{passive:true});
    this.box.onclick=e=>this.tap(e);this.size();
    new ResizeObserver(()=>this.draw(true)).observe(this.box);
  }
  size(){
    const z=this.zoom,sum=(n,f)=>{const a=new Float64Array(n+1);for(let i=0;i<n;i++)a[i+1]=a[i]+f(i)*z;return a};
    this.X=sum(this.cols,this.width);this.Y=sum(this.rows,this.height);this.S=this.side*Math.max(1,z*.9);this.H=this.top*Math.max(1,z*.9);
    this.all.style.width=this.S+this.X[this.cols]+"px";this.all.style.height=this.H+this.Y[this.rows]+"px";this.box.style.fontSize=14*z+"px";
    this.cover=new Map();for(const m of this.merges)if((m.r2-m.r1+1)*(m.c2-m.c1+1)<2e4)for(let r=m.r1;r<=m.r2;r++)for(let c=m.c1;c<=m.c2;c++)this.cover.set(r*16384+c,m);
    this.shown=null;
  }
  find(a,v){let lo=0,hi=a.length-1;while(lo<hi-1){const m=(lo+hi)>>1;if(a[m]<=v)lo=m;else hi=m}return lo}
  put(e,x,y,w,h){e.style.cssText+=`;inset-inline-start:${x}px;top:${y}px;width:${w}px;height:${h}px`;return e}
  draw(force){
    const b=this.box,x=Math.abs(b.scrollLeft),y=b.scrollTop,w=b.clientWidth,h=b.clientHeight;if(!w||!h)return;
    const c1=this.find(this.X,x),c2=Math.min(this.cols-1,this.find(this.X,x+w)),r1=this.find(this.Y,y),r2=Math.min(this.rows-1,this.find(this.Y,y+h)),s=this.shown;
    if(!force&&s&&c1>=s.c1&&c2<=s.c2&&r1>=s.r1&&r2<=s.r2)return;
    const v=this.shown={c1:Math.max(0,c1-2),c2:Math.min(this.cols-1,c2+3),r1:Math.max(0,r1-15),r2:Math.min(this.rows-1,r2+20)};
    const {X,Y,S,H}=this,heads=[],sides=[],cells=[];
    const corner=el("div","side corner");corner.style.cssText=`position:sticky;inset-inline-start:0;width:${S}px;height:${H}px`;heads.push(corner);
    for(let c=v.c1;c<=v.c2;c++){const d=el("div","top"+(this.now&&this.now.c===c?" picked":""));d.dataset.c=c;d.append(...[].concat(this.head(c)));heads.push(this.put(d,S+X[c],0,X[c+1]-X[c],H))}
    for(let r=v.r1;r<=v.r2;r++){if(Y[r+1]===Y[r])continue;const d=el("div","side"+(this.now&&this.now.r===r?" picked":""),this.sideOf?this.sideOf(r):String(r+1));d.dataset.r=r;sides.push(this.put(d,0,H+Y[r],S,Y[r+1]-Y[r]))}
    const one=(r,c,r2=r,c2=c)=>{
      const i=this.cell(r,c),isNow=this.now&&this.now.r>=r&&this.now.r<=r2&&this.now.c>=c&&this.now.c<=c2;
      let to=c2;if(i&&i.spill&&X[c2+1]-X[c]<i.text.length*9*this.zoom)while(to+1<this.cols&&to-c<12&&!this.cover.has(r*16384+to+1)){const n=this.cell(r,to+1);if(n&&n.text!=="")break;to++;if(X[to+1]-X[c]>i.text.length*9*this.zoom)break}
      const d=el("div","cell"+(isNow?" now":"")+(i&&i.cls?" "+i.cls:""));if(i){d.append(el("span","",i.text));if(i.style)d.style.cssText=i.style}
      if(to>c2)d.style.zIndex=1,d.style.pointerEvents="none",d.style.borderInlineEnd="0";
      d.dataset.r=r;d.dataset.c=c;return this.put(d,S+X[c],H+Y[r],X[to+1]-X[c],Y[r2+1]-Y[r])};
    const drawn=new Set();
    for(let r=v.r1;r<=v.r2;r++){if(Y[r+1]===Y[r])continue;for(let c=v.c1;c<=v.c2;c++){
      if(X[c+1]===X[c])continue;const m=this.cover.get(r*16384+c);
      if(m){if(!drawn.has(m)){drawn.add(m);cells.push(one(m.r1,m.c1,m.r2,m.c2))}}else cells.push(one(r,c))}}
    this.heads.replaceChildren(...heads);this.sides.replaceChildren(...sides);this.cells.replaceChildren(...cells);
  }
  tap(e){
    const t=e.target.closest(".top"),s=e.target.closest(".side");
    if(t)return this.onHead&&this.onHead(+t.dataset.c);if(s)return s.dataset.r!==undefined&&this.onSide&&this.onSide(+s.dataset.r);
    // By place, because long text lies over the cells next to it.
    const b=this.all.getBoundingClientRect(),x=(this.rtl?b.right-e.clientX:e.clientX-b.left)-this.S,y=e.clientY-b.top-this.H;
    if(x<0||y<0||x>=this.X[this.cols]||y>=this.Y[this.rows])return;
    this.select(this.find(this.Y,y),this.find(this.X,x));
  }
  select(r,c,quiet){
    r=Math.max(0,Math.min(this.rows-1,r));c=Math.max(0,Math.min(this.cols-1,c));const m=this.cover.get(r*16384+c);if(m){r=m.r1;c=m.c1}
    this.now={r,c};const b=this.box,x=Math.abs(b.scrollLeft),y=b.scrollTop,w=b.clientWidth-this.S,h=b.clientHeight-this.H;
    let nx=x,ny=y;if(this.X[c]<x)nx=this.X[c];else if(this.X[c+1]>x+w)nx=Math.min(this.X[c],this.X[c+1]-w);if(this.Y[r]<y)ny=this.Y[r];else if(this.Y[r+1]>y+h)ny=Math.min(this.Y[r],this.Y[r+1]-h);
    if(nx!==x||ny!==y)b.scrollTo({left:this.rtl?-nx:nx,top:ny});this.draw(true);if(!quiet&&this.onTap)this.onTap(r,c);
  }
  scale(by){this.zoom=Math.min(2.5,Math.max(.5,this.zoom+by));this.size();this.draw(true)}
}
const letters=c=>{let s="";for(c++;c>0;c=Math.floor((c-1)/26))s=String.fromCharCode(65+(c-1)%26)+s;return s};
// The line in which the chosen cell is changed.
function cellLine(done){
  const name=el("b"),area=el("textarea"),ok=tool(I.tick,T.save,()=>commit(1));area.rows=1;area.placeholder=T.cellHint;area.enterKeyHint="next";area.autocapitalize="off";area.spellcheck=false;
  const box=el("div","",name,area,ok);box.id="line";box.hidden=true;let was="",spot=null,may=false;
  const fit=()=>{area.style.height="40px";area.style.height=Math.min(130,area.scrollHeight+2)+"px"};
  const commit=move=>{const s=spot,v=area.value;if(s&&may&&v!==was){was=v;done(s,v)}if(move&&s)L.onMove&&L.onMove(s,move)};
  area.oninput=()=>{fit();if(may&&area.value!==was&&!F.dirty)edited()};area.onkeydown=e=>{if(e.key==="Enter"&&!e.shiftKey&&!e.altKey){e.preventDefault();commit(1)}else if(e.key==="Escape"){area.value=was;fit()}else if(e.key==="Tab"){e.preventDefault();commit(e.shiftKey?-2:2)}};
  const L={box,commit:()=>commit(0),show(s,title,value,can){commit(0);spot=s;may=can;was=value;name.textContent=title;area.value=value;area.readOnly=!can;ok.hidden=!can;box.hidden=false;fit()},hide(){commit(0);spot=null;box.hidden=true},focus(){area.focus({preventScroll:true});area.setSelectionRange(area.value.length,area.value.length)}};
  return L;
}

// --- colours
const words=t=>new Set(t.split(" "));
const C="break case catch class const continue default do else enum export extends extern false final finally for if implements import in instanceof interface new null override package private protected public return static super switch this throw throws true try typeof var void while yield async await function let of delete undefined abstract namespace using struct union unsigned signed int long short char float double bool boolean string byte auto register sizeof typedef volatile goto template typename virtual operator friend explicit inline constexpr nullptr foreach readonly sealed internal partial params ref out is as get set value where select from object dynamic";
const LANGS={
  c:{line:["//"],blocks:[["/*","*/","c"]],words:words(C),hash:1},
  js:{line:["//"],blocks:[["/*","*/","c"],["`","`","s"]],words:words(C+" type keyof declare any unknown never number symbol constructor static debugger with")},
  rs:{line:["//"],blocks:[["/*","*/","c"]],chars:1,words:words("as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize String Vec Option Result Some None Ok Err Box")},
  go:{line:["//"],blocks:[["/*","*/","c"],["`","`","s"]],words:words("break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var true false nil string int int64 float64 bool byte error rune any make new len append")},
  kt:{line:["//"],blocks:[["/*","*/","c"],['"""','"""',"s"]],words:words(C+" fun val when object companion data sealed init it by lateinit open suspend func guard protocol extension defer nil some mixin late required dart")},
  php:{line:["//","#"],blocks:[["/*","*/","c"]],words:words(C+" echo print require require_once include include_once function use global isset unset array elseif endif foreach endforeach as self parent fn match php")},
  py:{line:["#"],blocks:[['"""','"""',"s"],["'''","'''","s"]],words:words("and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return True try while with yield match case self print")},
  sh:{line:["#"],words:words("if then else elif fi for while until do done case esac in function return exit local export source echo cd set unset read shift test true false alias sudo begin end def module require attr_accessor nil unless elsif yield self")},
  ps:{line:["#"],blocks:[["<#","#>","c"]],fold:1,words:words("if else elseif switch foreach for while do until function param return begin process end try catch finally throw break continue in filter exit class enum using true false null")},
  bat:{start:/^\s*(@?rem\b|::)/i,fold:1,words:words("echo off on set if else for in do goto call exit setlocal endlocal not exist defined errorlevel equ neq lss leq gtr geq shift pause start cd copy move del rd md mkdir rmdir type title color cls pushd popd nul rem")},
  lua:{line:["--"],blocks:[["--[[","]]","c"],["[[","]]","s"]],words:words("and break do else elseif end false for function goto if in local nil not or repeat return then true until while where let module import data type instance")},
  sql:{line:["--"],blocks:[["/*","*/","c"]],fold:1,words:words("select from where and or not null is in like between exists insert into values update set delete create table view index trigger unique primary key foreign references drop alter add column constraint default check as on join inner left right outer full cross union all distinct group by order having limit offset asc desc case when then else end begin commit rollback transaction if integer int text real blob varchar char date datetime numeric boolean autoincrement count sum avg min max cast coalesce with recursive returning pragma explain vacuum")},
  css:{line:[],blocks:[["/*","*/","c"]],words:words("important media supports keyframes import font-face from to and not only"),keys:/^(\s*(?:--)?[\w-]+)(?=\s*:[^{]*(;|$))/},
  json:{line:["//"],blocks:[["/*","*/","c"]],words:words("true false null"),json:1},
  ini:{line:[";","#"],words:words("true false yes no on off"),keys:/^(\s*[^=\[;#"']+?)(?=\s*=)/,section:/^\s*\[.*\]\s*$/},
  yaml:{line:["#"],words:words("true false null yes no"),keys:/^(\s*-?\s*[^\s:#"'][^:#]*|\s*-?\s*"[^"]*")(?=:(\s|$))/},
  html:{markup:1},md:{md:1},diff:{diff:1},none:{none:1}
};
const ENDS={c:"c h cc cpp cxx hpp cs java scala m proto less scss dart",js:"js mjs cjs jsx ts tsx vue svelte",rs:"rs zig",go:"go",kt:"kt swift",php:"php",py:"py pyw",sh:"sh bash rb r tf ex exs env conf gitignore editorconfig asm properties",ps:"ps1 psm1",bat:"bat cmd",lua:"lua hs",sql:"sql",css:"css",json:"json jsonc ipynb",ini:"ini inf cfg toml config reg",yaml:"yaml yml",html:"html htm xml xaml svg csproj sln",md:"md markdown rst",diff:"diff patch"};
const endOf=name=>name.includes(".")?name.split(".").pop().toLowerCase():"";
const esc=t=>t.replace(/&/g,"&amp;").replace(/</g,"&lt;");
const paint=(c,t)=>t?`<span class="t-${c}">${esc(t)}</span>`:"";
const safe=t=>t.replace(/[.*+?^${}()|[\]\\]/g,"\\$&");
function lexer(g){
  if(g.none)return line=>[esc(line),0];
  if(g.diff)return line=>[/^(\+\+\+|---|@@|diff |index )/.test(line)?paint("h",line):line[0]==="+"?paint("s",line):line[0]==="-"?paint("k",line):esc(line),0];
  if(g.md)return(line,s)=>{
    if(/^\s*(```|~~~)/.test(line))return[paint("c",line),s?0:1];if(s)return[paint("s",line),1];if(/^#{1,6}\s/.test(line))return[paint("h",line),0];
    return[line.split(/(`[^`]+`|\*\*[^*]+\*\*|!?\[[^\]]*\]\([^)]*\)|^\s*(?:[-*+]|\d+[.)])\s|^\s*>.*$)/).map((p,i)=>i%2?paint(p[0]==="`"?"s":p[0]==="*"&&p[1]==="*"?"h":/^!?\[/.test(p)?"t":"k",p):esc(p)).join(""),0]};
  if(g.markup)return(line,s)=>{
    let out="",i=0;
    while(i<line.length){
      if(s===1){const e=line.indexOf("-->",i);if(e<0)return[out+paint("c",line.slice(i)),1];out+=paint("c",line.slice(i,e+3));i=e+3;s=0;continue}
      if(s===2){const re=/"[^"]*"?|'[^']*'?|\/?>|[^\s"'>\/=]+|\s+|[=\/]/y;re.lastIndex=i;const m=re.exec(line);if(!m){out+=esc(line.slice(i));break}const t=m[0];i+=t.length;if(t.endsWith(">")&&t.length<3){out+=paint("t",t);s=0}else out+=/^["']/.test(t)?paint("s",t):/^[\s=\/]/.test(t)?esc(t):paint("n",t);continue}
      const a=line.indexOf("<",i);if(a<0){out+=esc(line.slice(i));break}out+=esc(line.slice(i,a));
      if(line.startsWith("<!--",a)){s=1;i=a;continue}const m=/^<[\/?!]?[\w:.-]*/.exec(line.slice(a));out+=m[0].length>1?paint("t",m[0]):"&lt;";i=a+m[0].length;if(m[0].length>1)s=2;
    }
    return[out,s]};
  const blocks=g.blocks||[],quote=`"(?:\\\\.|[^"\\\\])*"?`,single=g.chars?`'(?:\\\\[^']+|[^'\\\\])'`:`'(?:\\\\.|[^'\\\\])*'?`;
  const re=new RegExp([blocks.length?`(${blocks.map(b=>safe(b[0])).join("|")})`:"(\\b\\B)",(g.line||[]).length?`((?:${g.line.map(l=>l==="#"?"(?<![\\w$&])#":safe(l)).join("|")}).*)`:"(\\b\\B)",`(${quote}|${single})`,"((?<![\\w$])(?:0[xX][\\da-fA-F_]+|\\d[\\d_.]*(?:[eE][+-]?\\d+)?\\w*|#[\\da-fA-F]{3,8}\\b))","([@$]?[A-Za-z_\\u0600-\\u06ff][\\w$\\u0600-\\u06ff-]*)"].join("|"),"g");
  return(line,s)=>{
    let out="",i=0;
    if(g.start&&g.start.test(line))return[paint("c",line),0];
    if(s){const b=blocks[s-1],e=line.indexOf(b[1]);if(e<0)return[paint(b[2],line),s];i=e+b[1].length;out=paint(b[2],line.slice(0,i));s=0}
    else if(g.section&&g.section.test(line))return[paint("h",line),0];
    else if(g.keys){const m=g.keys.exec(line);if(m){out=paint("t",m[1]);i=m[1].length}}
    for(;;){
      re.lastIndex=i;const m=re.exec(line);if(!m)break;out+=esc(line.slice(i,m.index));let t=m[0];i=m.index+t.length;
      if(m[1]){const n=blocks.findIndex(b=>b[0]===t),e=line.indexOf(blocks[n][1],i);if(e<0)return[out+paint(blocks[n][2],line.slice(m.index)),n+1];i=e+blocks[n][1].length;out+=paint(blocks[n][2],line.slice(m.index,i))}
      else if(m[2])out+=paint("c",t);else if(m[3])out+=paint(g.json&&/^\s*:/.test(line.slice(i))?"t":"s",t);else if(m[4])out+=paint("n",t);
      else{const parts=g===LANGS.css||g===LANGS.ps?[t]:t.split(/(?=-)/);if(parts.length>1){i=m.index+parts[0].length;t=parts[0]}out+=g.words.has(g.fold?t.toLowerCase():t)?paint("k",t):line[i]==="("?paint("t",t):esc(t)}
    }
    return[out+esc(line.slice(i)),0]};
}

// --- text
const Text=(()=>{
  let text="",lines=[],states=[],lex=null,area,pre,page,scroll,huge=false,view="words",lang="none",isCode=false,undo=[],redo=[],last=0,grid=null,line=null;
  const look=Object.assign({wrap:null,numbers:true,size:14},store.get("editor",{}));
  const end=()=>endOf(F.name);
  const isTable=()=>/^(csv|tsv)$/.test(end()),canLook=()=>/^(md|markdown|html|htm|svg)$/.test(end());
  const wraps=()=>look.wrap??!isCode;
  // `states[i]` is what is still open, a comment for example, where line i begins.
  function draw(next){
    const all=next.split("\n"),old=lines,most=Math.min(old.length,all.length);let a=0,z=0;
    // Only the lines that changed are drawn again.
    if(pre.childElementCount!==old.length)pre.replaceChildren();
    else{while(a<most&&old[a]===all[a])a++;while(z<most-a&&old[old.length-1-z]===all[all.length-1-z])z++}
    const known=pre.childElementCount>0,st=known?states.slice(0,a+1):[0],made=document.createDocumentFragment();if(!st.length)st.push(0);
    const write=(d,i)=>{const r=lex(all[i],st[i]);d.innerHTML=r[0]||"<br>";st[i+1]=r[1]};
    for(let i=a;i<all.length-z;i++){const d=el("div");write(d,i);made.append(d)}
    const gone=[];if(known)for(let i=a,d=pre.children[a];i<old.length-z;i++,d=d.nextElementSibling)gone.push(d);
    const next_=known?gone.length?gone[gone.length-1].nextElementSibling:pre.children[a]||null:null;gone.forEach(d=>d.remove());pre.insertBefore(made,next_);
    for(let i=all.length-z,d=next_;i<all.length;i++,d=d.nextElementSibling){const j=i-all.length+old.length;if(states[j]===st[i]){for(let k=j+1;k<=old.length;k++)st.push(states[k]);break}write(d,i)}
    lines=all;states=st;page.style.setProperty("--digits",Math.max(2,String(all.length).length));
  }
  const value=()=>view==="table"?text:area.value;
  function record(next,a,b){
    if(next===text)return;
    const most=Math.min(next.length,text.length);let p=0,q=0;while(p<most&&next.charCodeAt(p)===text.charCodeAt(p))p++;while(q<most-p&&next.charCodeAt(next.length-1-q)===text.charCodeAt(text.length-1-q))q++;
    const gone=text.slice(p,text.length-q),came=next.slice(p,next.length-q),now=Date.now(),u=undo[undo.length-1];
    if(u&&now-last<900&&!gone&&p===u.at+u.came.length&&!came.includes("\n")&&!u.gone&&!redo.length)u.came+=came,u.b=b;
    else if(u&&now-last<900&&!came&&!u.came&&p+gone.length===u.at&&!redo.length)u.gone=gone+u.gone,u.at=p,u.b=b;
    else{undo.push({at:p,gone,came,a,b});if(undo.length>600)undo.shift()}
    last=now;redo=[];text=next;edited();keep();
  }
  let keeping=0;function keep(){clearTimeout(keeping);keeping=setTimeout(()=>{if(F.dirty&&text.length<1.5e6)try{dropDraft();sessionStorage.setItem(draftKey(),text)}catch{}},700)}
  function show(next,at,to=at){
    if(view==="table"){drawTable();return}if(view==="look"){drawLook();return}
    area.value=next;if(!huge)draw(next);area.setSelectionRange(at,to);reveal(at,to);
  }
  function put(at,length,came,a,b=a){const next=value().slice(0,at)+came+value().slice(at+length);record(next,area?area.selectionStart:0,b);last=0;show(next,a,b)}
  function step(from,to,back){const u=from.pop();if(!u)return;to.push(u);const gone=back?u.came:u.gone,came=back?u.gone:u.came;text=text.slice(0,u.at)+came+text.slice(u.at+gone.length);last=0;F.edits++;F.dirty=true;guard();keep();show(text,Math.min(text.length,u.at+came.length))}
  const lineAt=at=>{let n=0,i=-1;while((i=text.indexOf("\n",i+1))>=0&&i<at)n++;return n};
  function reveal(at){
    if(huge){area.scrollTop=Math.max(0,lineAt(at)*22-area.clientHeight/2);return}
    const d=pre.children[lineAt(at)];if(!d)return;const top=d.offsetTop,h=scroll.clientHeight;if(top<scroll.scrollTop+20||top+d.offsetHeight>scroll.scrollTop+h-40)scroll.scrollTop=Math.max(0,top-h/3);
    if(!wraps()){const col=at-text.lastIndexOf("\n",at-1)-1,x=col*look.size*.56;if(x<scroll.scrollLeft||x>scroll.scrollLeft+scroll.clientWidth-60)scroll.scrollLeft=Math.max(0,x-scroll.clientWidth/2)}
  }
  const unit=()=>{const m=/^(\t|  +)\S/m.exec(text.slice(0,2e5));return m?m[1][0]==="\t"?"\t":m[1].length<=4?m[1]:"    ":"    "};
  function insert(t,inside=0){const a=area.selectionStart,b=area.selectionEnd;put(a,b-a,t,a+t.length-inside)}
  function keys(){
    const f=$("foot");f.className="keys";const key=(name,t,inside)=>{const b=el("button","",name);b.onpointerdown=e=>e.preventDefault();b.onclick=()=>{const a=area.selectionStart,z=area.selectionEnd;if(inside&&z>a)put(a,z-a,t[0]+text.slice(a,z)+t[1],a+1,z+1);else insert(t,inside)};return b};
    f.replaceChildren(key("⇥",unit()),key("{}","{}",1),key("()","()",1),key("[]","[]",1),key("<>","<>",1),key('""','""',1),key("''","''",1),...[..."=;:,./\\|&#$_-+*!?@%`~"].map(c=>key(c,c)));
  }
  function foot(){
    const f=$("foot");f.className="";
    const toggle=(k,d,t)=>tool(d,t,()=>{look[k]=k==="wrap"?!wraps():!look[k];store.set("editor",look);shape();foot()},k==="wrap"?wraps():look[k]);
    const other=(v,d,t)=>{const b=el("button","",t);b.style.cssText="display:flex;gap:6px;align-items:center";b.prepend(icon(d));b.setAttribute("aria-pressed",view===v);b.onclick=()=>turn(view===v?"words":v);return b};
    f.replaceChildren(...[isTable()&&other("table",I.table,T.table),canLook()&&other("look",I.look,T.look),
      ...(view==="words"?[tool(I.find,T.find,openFind),!huge&&toggle("wrap",I.wrap,T.wrap),!huge&&isCode&&toggle("numbers",I.numbers,T.numbers),!huge&&tool(I.smaller,T.smaller,()=>grow(-1)),!huge&&tool(I.larger,T.larger,()=>grow(1))]:[]),
      ...(view==="table"?[tool(I.smaller,T.smaller,()=>grid.scale(-.1)),tool(I.larger,T.larger,()=>grid.scale(.1))]:[])].filter(Boolean));
  }
  const grow=n=>{look.size=Math.min(28,Math.max(9,look.size+n));store.set("editor",look);shape()};
  function shape(){if(huge)return;page.className=(isCode?"code":"plain")+(wraps()?" wrap":"")+(isCode&&look.numbers?" numbers":"");page.style.setProperty("--size",look.size+"px")}
  function build(){
    huge=text.length>7e5||lines.length>15000||lines.some(l=>l.length>2e4);
    area=el("textarea");area.spellcheck=!isCode;area.autocapitalize=isCode?"off":"sentences";area.setAttribute("autocorrect",isCode?"off":"on");area.autocomplete="off";area.readOnly=!F.change;area.setAttribute("aria-label",F.name);
    if(huge){area.id="huge";if(!isCode)area.dir="auto";else area.dir="ltr";$("work").replaceChildren(area)}
    else{lines=[];states=[0];pre=el("pre");pre.setAttribute("aria-hidden","true");page=el("div","",pre,area);page.id="page";scroll=el("div","",page);scroll.id="scroll";$("work").replaceChildren(scroll);shape();draw(text)}
    area.value=text;area.setSelectionRange(0,0);
    let before=[0,0];area.onbeforeinput=e=>{
      before=[area.selectionStart,area.selectionEnd];
      if(e.inputType==="historyUndo"||e.inputType==="historyRedo"){e.preventDefault();e.inputType==="historyUndo"?step(undo,redo,true):step(redo,undo,false);head();return}
      if(e.inputType==="insertLineBreak"&&isCode&&!e.isComposing){const a=before[0],from=text.lastIndexOf("\n",a-1)+1,own=/^[ \t]*/.exec(text.slice(from,a))[0],opens=/[{(\[:]\s*$/.test(text.slice(from,a)),closes=/^[})\]]/.test(text.slice(before[1]));
        if(own||opens){e.preventDefault();const more=opens?own+unit():own;insert("\n"+more+(opens&&closes?"\n"+own:""),opens&&closes?own.length+1:0)}}
    };
    area.oninput=()=>{const v=area.value;record(v,before[0],area.selectionStart);if(!huge)draw(v)};
    area.onkeydown=e=>{if(e.key==="Tab"&&!e.ctrlKey&&!e.altKey&&isCode&&F.change){e.preventDefault();insert(unit())}};
    area.onfocus=()=>{if(isCode&&F.change)keys()};area.onblur=()=>foot();
  }
  // --- looking for something
  function openFind(){
    const p=$("panel");if(!p.hidden){p.hidden=true;return}
    const f=el("input"),r=el("input"),count=el("span","note","");f.type=r.type="text";f.placeholder=T.findHint;r.placeholder=T.replaceHint;f.enterKeyHint="search";f.autocapitalize=r.autocapitalize="off";f.dir=r.dir="auto";f.autocomplete=r.autocomplete="off";let exact=false;
    const all=()=>{const w=f.value;if(!w)return[];const re=new RegExp(safe(w),exact?"g":"gi"),t=value(),list=[];let m;while((m=re.exec(t))&&list.length<1e5)list.push(m.index);return list};
    const go=n=>{const list=all();if(!list.length){count.textContent=f.value?"0":"";return}const now=area.selectionStart;let at=n>0?list.findIndex(i=>i>(n===2?now-1:now)):list.findLastIndex(i=>i<now);if(at<0)at=n>0?0:list.length-1;count.replaceChildren(ltr(`${at+1} / ${list.length}`));area.setSelectionRange(list[at],list[at]+f.value.length);reveal(list[at]);light(list[at])};
    const light=at=>{pre&&pre.querySelectorAll(".t-m").forEach(e=>e.classList.remove("t-m"));if(huge)return;const d=pre.children[lineAt(at)];if(d){d.classList.add("t-m");setTimeout(()=>d.classList.remove("t-m"),1500)}};
    f.oninput=()=>go(2);f.onkeydown=e=>{if(e.key==="Enter"){e.preventDefault();go(e.shiftKey?-1:1)}};
    const one=el("button","",T.replace),every=el("button","",T.all);
    one.onclick=()=>{const a=area.selectionStart,b=area.selectionEnd,same=(x,y)=>exact?x===y:x.toLowerCase()===y.toLowerCase();if(f.value&&b>a&&same(text.slice(a,b),f.value)){put(a,b-a,r.value,a+r.value.length);go(2)}else go(1)};
    every.onclick=()=>{const n=all().length;if(!n)return;const next=value().replace(new RegExp(safe(f.value),exact?"g":"gi"),()=>r.value);put(0,value().length,next,0);count.textContent="";toast(T.replaced(n))};
    const cases=tool(I.cases,T.cases,()=>{exact=!exact;cases.setAttribute("aria-pressed",exact);go(2)},false);
    p.replaceChildren(el("div","",f,count,cases,tool(I.up,T.prev,()=>go(-1)),tool(I.down,T.next,()=>go(1)),tool(I.cross,T.close,()=>p.hidden=true)),...(F.change?[el("div","",r,one,every)]:[]));p.hidden=false;f.focus();
  }
  // --- other ways to see it
  function turn(to){
    if(line)line.commit();view=to;$("panel").hidden=true;
    if(to==="words"){line=grid=null;build()}else if(to==="table")drawTable();else drawLook();
    store.set("look|"+end(),to);foot();head();
  }
  function drawLook(){
    if(end()==="svg"){const m=el("img");m.src=URL.createObjectURL(new Blob([text],{type:"image/svg+xml"}));m.onload=()=>URL.revokeObjectURL(m.src);$("work").replaceChildren(el("div","picture",m))}
    else if(/^html?$/.test(end())){const f=el("iframe","look");f.setAttribute("sandbox","");f.srcdoc=text;$("work").replaceChildren(f)}
    else $("work").replaceChildren(markdown(text));
  }
  let rows=[],sep=",";
  function parse(){
    const n=text.length;if(end()==="tsv")sep="\t";else{const first=text.slice(0,text.indexOf("\n")<0?n:text.indexOf("\n")).replace(/"[^"]*"/g,"");sep=[",",";","\t","|"].map(s=>[first.split(s).length,s]).sort((a,b)=>b[0]-a[0])[0][1]}
    rows=[];let i=0;
    while(i<n||(!rows.length&&i===0)){
      const row={from:i,cells:[]};
      for(;;){
        let v="";
        if(text[i]==='"'){i++;for(;;){const q=text.indexOf('"',i);if(q<0){v+=text.slice(i);i=n;break}v+=text.slice(i,q);i=q+1;if(text[i]==='"'){v+='"';i++}else break}}
        let j=i;while(j<n&&text[j]!==sep&&text[j]!=="\n")j++;v+=text.slice(i,j);i=j;row.cells.push(v);
        if(text[i]===sep)i++;else break;
      }
      row.to=i;rows.push(row);if(text[i]==="\n")i++;else break;
    }
  }
  const quoteCell=v=>v.includes(sep)||/["\n]/.test(v)||/^\s|\s$/.test(v)?'"'+v.replace(/"/g,'""')+'"':v;
  const wide=()=>rows.reduce((m,r)=>Math.max(m,r.cells.length),1);
  const write=cells=>cells.map(quoteCell).join(sep);
  function drawTable(){
    parse();const spot=grid&&grid.now,at=grid&&[grid.box.scrollLeft,grid.box.scrollTop],zoom=grid?grid.zoom:1,cols=wide();
    const need=Array.from({length:cols},(_,c)=>{let m=3;for(let r=0;r<Math.min(rows.length,200);r++)m=Math.max(m,(rows[r].cells[c]||"").length);return Math.min(260,m*8.2+18)});
    line=cellLine((s,v)=>setCell(s.r,s.c,v));line.onMove=(s,m)=>{grid.select(s.r+(m===1?1:0),s.c+(m===2?1:m===-2?-1:0));line.focus()};
    grid=new Grid({rows:rows.length,cols,zoom,width:c=>need[c],height:()=>30,side:Math.max(40,String(rows.length).length*9+16),head:letters,rtl:/[\u0600-\u06ff]/.test((rows[0]||{cells:[]}).cells[0]||""),
      cell:(r,c)=>{const v=rows[r].cells[c];return v===undefined?null:{text:v.replace(/\n/g," ↵ "),style:r?"":"font-weight:600;background:var(--bg)"}},
      onTap:(r,c)=>line.show({r,c},letters(c)+(r+1),rows[r].cells[c]??"",F.change),onSide:r=>F.change&&rowMenu(r),onHead:c=>F.change&&colMenu(c)});
    $("work").replaceChildren(line.box,grid.box);grid.draw(true);if(at)grid.box.scrollTo(at[0],at[1]);if(spot)grid.select(spot.r,spot.c);
  }
  function setCell(r,c,v){const row=rows[r];if((row.cells[c]??"")===v)return;const cells=[...row.cells];while(cells.length<c)cells.push("");cells[c]=v;swap(row.from,row.to,write(cells))}
  function swap(from,to,came){record(text.slice(0,from)+came+text.slice(to),0,0);last=0;const now=grid.now,cols=wide(),count=rows.length;parse();if(rows.length===count&&wide()===cols){grid.now=now;grid.draw(true)}else drawTable()}
  function rowMenu(r){line.hide();menu(T.row+" "+(r+1),"",[act(I.add,T.addRow,()=>{const e=rows[r].to;swap(e,e,"\n"+write(Array(rows[r].cells.length).fill("")))}),rows.length>1&&act(I.del,T.delRow,()=>{const isLast=r===rows.length-1;swap(isLast?rows[r-1].to:rows[r].from,isLast?rows[r].to:rows[r+1].from,"")},"bad")])}
  function colMenu(c){line.hide();const redoAll=f=>{const ends=text.endsWith("\n")?"\n":"";swap(0,text.length,rows.map(r=>write(f([...r.cells]))).join("\n")+ends)};menu(letters(c),"",[act(I.add,T.addCol,()=>redoAll(x=>{while(x.length<=c)x.push("");x.splice(c+1,0,"");return x})),wide()>1&&act(I.del,T.delCol,()=>redoAll(x=>{x.splice(c,1);return x.length?x:[""]}),"bad")])}
  function tidy(){
    try{JSON.parse(text)}catch(x){const m=/position (\d+)/.exec(x.message);if(m&&view==="words"){area.setSelectionRange(+m[1],+m[1]+1);reveal(+m[1])}toast(T.badJson+(m?` (${T.line}: ${lineAt(+m[1])+1})`:""));return}
    // Piece by piece, so that long numbers stay as they are.
    const parts=text.match(/"(?:\\.|[^"\\])*"|[{}\[\],:]|[^\s{}\[\],:"]+/g);let out="",deep=0;const nl=()=>"\n"+"  ".repeat(deep);
    parts.forEach((p,i)=>{const n=parts[i+1];if(p==="{"||p==="["){out+=p;if(n==="}"||n==="]")return;deep++;out+=nl()}else if(p==="}"||p==="]"){if(parts[i-1]!=="{"&&parts[i-1]!=="["){deep--;out+=nl()}out+=p}else if(p===",")out+=p+nl();else if(p===":")out+=": ";else out+=p});
    put(0,text.length,out+(text.endsWith("\n")?"\n":""),0);
  }
  return{isText:true,
    open(t){
      text=t.replace(/\r\n?/g,"\n");undo=[];redo=[];lang=F.view==="words"?"none":Object.keys(ENDS).find(k=>ENDS[k].split(" ").includes(end()))||(/^(dockerfile|makefile)$/i.test(F.name)?"sh":"none");isCode=!["none","md"].includes(lang)||/^(log|csv|tsv)$/.test(end());lex=lexer(LANGS[lang]);lines=text.split("\n");
      let old=null;try{old=F.change&&sessionStorage.getItem(draftKey())}catch{}
      const first=F.view==="words"?"words":store.get("look|"+end(),end()==="svg"?"look":isTable()?"table":"words");view=(first==="table"&&isTable())||(first==="look"&&canLook())?first:"words";
      if(view==="words")build();else if(view==="table")drawTable();else drawLook();foot();
      if(old&&old!==text)menu(T.draft,"",[act(I.tick,T.goOn,()=>{if(view!=="words")turn("words");put(0,text.length,old,0);head()}),act(I.del,T.drop,dropDraft,"bad")]);
    },
    pack(){if(line)line.commit();return text},
    canUndo:()=>undo.length>0,canRedo:()=>redo.length>0,undo(){if(line)line.commit();step(undo,redo,true)},redo:()=>step(redo,undo,false),
    find(){if(view!=="words")turn("words");openFind()},
    about:()=>[T.lines+": "+text.split("\n").length.toLocaleString("en"),F.letters&&T.letters+": "+F.letters].filter(Boolean).join(" · "),
    menu:()=>[act(I.find,T.find,()=>Text.find()),act(I.line,T.line,()=>{if(view!=="words")turn("words");const n=text.split("\n").length;question(T.lineAsk(n),"",T.go,v=>{const k=Math.max(1,Math.min(n,parseInt(v.replace(/[٠-٩]/g,d=>"٠١٢٣٤٥٦٧٨٩".indexOf(d)))||1));let p=0;for(let i=1;i<k;i++)p=text.indexOf("\n",p)+1;area.focus({preventScroll:true});area.setSelectionRange(p,p);reveal(p)},{inputMode:"numeric"})}),
      F.change&&lang==="json"&&act(I.format,T.format,()=>{if(view!=="words")turn("words");tidy()}),act(I.copy,T.copyAll,()=>toast(copyText(text)?T.copied:T.broken))]};
})();

// What Markdown means; only text nodes, so nothing in it can run.
function markdown(text){
  const out=el("div","look"),rows=text.split("\n");let i=0;
  const inline=(to,t)=>{
    const re=/(`+)(.+?)\1|\*\*(.+?)\*\*|__(.+?)__|~~(.+?)~~|(?<![\w*])\*(?!\s)(.+?)\*|(?<!\w)_(?!\s)(.+?)_(?!\w)|(!?)\[([^\]]*)\]\(([^)\s]*)[^)]*\)|<?(https?:\/\/[^\s<>)]+)>?/g;let p=0,m;
    while((m=re.exec(t))){to.append(t.slice(p,m.index));p=re.lastIndex;
      if(m[2]!==undefined)to.append(el("code","",m[2]));else if(m[3]??m[4]){const b=el("strong");inline(b,m[3]??m[4]);to.append(b)}else if(m[5]){const b=el("s");inline(b,m[5]);to.append(b)}else if(m[6]??m[7]){const b=el("em");inline(b,m[6]??m[7]);to.append(b)}
      else if(m[8])to.append(el("em","note","▣ "+(m[9]||m[10])));else{const a=el("a");const url=m[10]??m[11];if(/^https?:/.test(url)){a.href=url;a.target="_blank";a.rel="noreferrer"}if(m[9]!==undefined)inline(a,m[9]);else a.append(url);to.append(a)}}
    to.append(t.slice(p));return to};
  const isStart=l=>/^\s*$|^#{1,6}\s|^\s*(```|~~~)|^\s*>|^\s*([-*+]|\d+[.)])\s|^\s*([-*_]\s*){3,}$/.test(l);
  const list=indent=>{const m=/^(\s*)([-*+]|\d+[.)])\s/.exec(rows[i]),box=el(/\d/.test(m[2])?"ol":"ul");box.dir="auto";if(/\d/.test(m[2]))box.start=parseInt(m[2]);
    while(i<rows.length){const k=/^(\s*)([-*+]|\d+[.)])\s+(.*)$/.exec(rows[i]);if(!k){if(/^\s+\S/.test(rows[i])&&box.lastChild&&!isStart(rows[i].trim())){box.lastChild.append(" ");inline(box.lastChild,rows[i].trim());i++;continue}break}
      if(k[1].length<indent)break;if(k[1].length>indent+1&&box.lastChild){box.lastChild.append(list(k[1].length));continue}
      const li=el("li"),t=/^\[([ xX])\]\s/.exec(k[3]);if(t)li.append(t[1]===" "?"☐ ":"☑ ");inline(li,t?k[3].slice(4):k[3]);box.append(li);i++}
    return box};
  while(i<rows.length){
    const l=rows[i];let m;
    if(/^\s*$/.test(l)){i++;continue}
    if((m=/^\s*(```|~~~)/.exec(l))){const code=[];i++;while(i<rows.length&&!rows[i].trim().startsWith(m[1]))code.push(rows[i++]);i++;out.append(el("pre","",el("code","",code.join("\n"))));continue}
    if((m=/^(#{1,6})\s+(.*?)\s*#*$/.exec(l))){out.append(inline(el("h"+m[1].length),m[2]));i++;continue}
    if(/^\s*([-*_]\s*){3,}$/.test(l)){out.append(el("hr"));i++;continue}
    if(/^\s*>/.test(l)){const q=[];while(i<rows.length&&/^\s*>/.test(rows[i]))q.push(rows[i++].replace(/^\s*>\s?/,""));const b=markdown(q.join("\n")),box=el("blockquote");box.append(...b.childNodes);out.append(box);continue}
    if(/^\s*([-*+]|\d+[.)])\s/.test(l)){out.append(list(/^\s*/.exec(l)[0].length));continue}
    if(l.includes("|")&&/^\s*\|?\s*:?-{2,}/.test(rows[i+1]||"")){const cut=r=>r.trim().replace(/^\||\|$/g,"").split(/(?<!\\)\|/).map(c=>c.trim().replace(/\\\|/g,"|")),t=el("table");t.append(el("tr","",...cut(l).map(c=>inline(el("th"),c))));i+=2;while(i<rows.length&&rows[i].includes("|"))t.append(el("tr","",...cut(rows[i++]).map(c=>inline(el("td"),c))));out.append(t);continue}
    const p=[l.trim()];i++;while(i<rows.length&&!isStart(rows[i]))p.push(rows[i++].trim());out.append(inline(el("p"),p.join(" ")));
  }
  return out;
}
