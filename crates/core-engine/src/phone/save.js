// Files of the computer, for the phone to keep. Browsers do not extend the
// answer to their warning about the certificate to what they download by
// themselves (a link with "download"), and stop at the first byte. So the page
// fetches the file and hands it over. What is too much for the memory of a phone
// is opened like a page instead, which the answer does cover; the browser saves
// it, because the computer says that it is an attachment.
const SAVE={en:{takes:"Downloading…",lost:"The computer cannot be reached",gone:"The file could not be read",cut:"The download was cut off. Try again"},
ar:{takes:"جارٍ التنزيل…",lost:"تعذر الوصول إلى الكمبيوتر",gone:"تعذرت قراءة الملف",cut:"انقطع التنزيل. حاول مرة أخرى"}}[document.documentElement.lang==="ar"?"ar":"en"];
const MOST_IN_PAGE=48*1024*1024;
function follow(href,name){const a=document.createElement("a");a.href=href;if(name)a.setAttribute("download",name);a.style.display="none";document.body.append(a);a.click();a.remove()}
async function download(href,name){
  const stop=new AbortController(),large=()=>{stop.abort();follow(href)};
  const begun=Date.now();let told=0,answer;
  const tell=(got,all)=>{if(Date.now()-begun>400&&Date.now()-told>300){told=Date.now();toast(SAVE.takes+(all?" "+Math.floor(got/all*100)+"%":""))}};
  const wait=setInterval(()=>answer||tell(),200);
  try{answer=await fetch(href,{cache:"no-store",signal:stop.signal})}catch{return toast(SAVE.lost)}finally{clearInterval(wait)}
  if(!answer.ok){const why=await answer.text().catch(()=>"");return toast((T.why&&T.why[why])||why||SAVE.gone)}
  const all=Number(answer.headers.get("Content-Length"))||0,parts=[];let got=0;
  if(all>MOST_IN_PAGE)return large();
  try{
    const from=answer.body.getReader();
    for(;;){const{done,value}=await from.read();if(done)break;parts.push(value);got+=value.length;if(got>MOST_IN_PAGE)return large();tell(got,all)}
  }catch{return toast(SAVE.cut)}
  if(all&&got!==all)return toast(SAVE.cut);
  const called=/filename\*=UTF-8''([^;]+)/.exec(answer.headers.get("Content-Disposition")||"");
  const url=URL.createObjectURL(new Blob(parts,{type:answer.headers.get("Content-Type")||"application/octet-stream"}));
  follow(url,name||(called?decodeURIComponent(called[1]):"file"));
  if(told)$("toast").hidden=true;
  setTimeout(()=>URL.revokeObjectURL(url),60000);
}
