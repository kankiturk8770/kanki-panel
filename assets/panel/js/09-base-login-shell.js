// (3.85) the browser's storage may refuse (private mode, a full quota, storage switched off): the panel then works
// without remembering the choices, it never stops on it
function lsGet(k){try{return localStorage.getItem(k)}catch(e){return null}}
function lsSet(k,v){try{localStorage.setItem(k,v)}catch(e){console.warn('storage: '+k+' not kept')}}
var S={lang:lsGet('kk_lang')||'fa',theme:lsGet('kk_theme')||'dark',color:lsGet('kk_color')||'gold',token:'',me:null,page:'dash',users:[],nodes:[],ov:null,sel:{},q:'',filter:'all',pf:'all',sort:'new',size:12,pg:1,timer:null,timer2:null};
// a server is one word everywhere: nodes and tunnel servers are the same servers
var WFA=[
 // the panel's answers with a port or a name in them (tunnels, the smart test)
 [/^(UDP|TCP) port (\d+) is already used by the tunnel "([^"]*)"$/,'پورت $1 $2 را تانل «$3» گرفته است'],
  [/^(UDP|TCP) port (\d+) on (.+?) is already used by (.+?): pick another port$/,'پورت $1 $2 روی $3 را $4 گرفته است؛ پورت دیگری انتخاب کن'],
 [/^(UDP|TCP) port (\d+) is already used by (.+)$/,'پورت $1 $2 را «$3» گرفته است'],
 [/^port (\d+) is already used by (.+)$/,'پورت $1 را «$2» گرفته است'],
 [/^(UDP|TCP) port (\d+) is used twice in this tunnel$/,'پورت $1 $2 در این تانل دو بار آمده'],
 [/^UDP port ([\d, ]+) is busy$/,'پورت UDP $1 اشغال است'],
 [/^the clocks of the two servers differ by (\d+) s \(more than (\d+) s\): set the time on both$/,'ساعت دو سرور $1 ثانیه با هم فرق دارد (بیش از $2 ثانیه): ساعت هر دو را درست کن'],
 [/the clocks of this server and the panel differ by more than (\d+) s: set the time on both/,'ساعت این سرور و پنل بیش از $1 ثانیه فرق دارد: ساعت هر دو را درست کن'],
 [/^(.+): the link closed$/,'$1: اتصال بسته شد'],
 [/سرورهای تانل/g,'سرورها'],[/سرور تانل/g,'سرور'],[/Nodeها/g,'سرورها'],[/نودهای/g,'سرورهای'],[/نودها/g,'سرورها'],[/نودی/g,'سروری'],[/نود/g,'سرور']],
 WEN=[[/\bTunnel servers\b/g,'Servers'],[/\btunnel servers\b/g,'servers'],[/\bTunnel server\b/g,'Server'],[/\btunnel server\b/g,'server'],[/\bNodes\b/g,'Servers'],[/\bnodes\b/g,'servers'],[/\bNode\b/g,'Server'],[/\bnode\b/g,'server']];
function t(k){var s=S.lang=='fa'&&FA[k]?FA[k]:k;if(typeof s!='string')return s;(S.lang=='fa'?WFA:WEN).forEach(function(r){s=s.replace(r[0],r[1])});return s}
function $(s,r){return (r||document).querySelector(s)}
// ---------------------------------------------------------------- calm refreshes
// The pages redraw their lists every few seconds. Swapping in new HTML rebuilt every element: an open
// drawer jumped back to its top, rows lost their scroll, entrance animations ran again and the page
// blinked. Inside a page, new HTML is now laid over what is there: an element that stays is kept and
// only what changed is touched. (A whole new page, a dialog or an emptied box is still built afresh.)
(function(){
var D=Object.getOwnPropertyDescriptor(Element.prototype,'innerHTML');if(!D||!D.set)return;
// what the look layers add after a draw (drawer header, chips, pencils, edges …): left where it is
var DECO=/(^|\s)(k310dh|kd-crail|kd-pen|kd-edge|k310ki|k310sub|k38qa|k310strip|k310dash|k310res|k310orb|k310brand|kd-lay)(\s|$)/;
function deco(n){return n.nodeType==1&&DECO.test(n.getAttribute('class')||'')}
function key(n){return n.nodeType==1?(n.id||'')+'|'+(n.getAttribute('data-key')||'')+'|'+(n.getAttribute('data-acc')||''):''}
function same(a,b){return a.nodeType==b.nodeType&&a.nodeName==b.nodeName&&key(a)==key(b)}
function attrs(o,n){var i,a;
 // a <details> the admin opened stays open (its «open» is theirs, not the page's)
 for(i=o.attributes.length-1;i>=0;i--){a=o.attributes[i].name;if(!n.hasAttribute(a)&&!(o.nodeName=='CANVAS'&&(a=='width'||a=='height'))&&!(o.nodeName=='DETAILS'&&a=='open'))o.removeAttribute(a)}
 for(i=0;i<n.attributes.length;i++){a=n.attributes[i];if(o.getAttribute(a.name)!==a.value)o.setAttribute(a.name,a.value)}}
// a control keeps its live value apart from its attribute: one the admin is not in now shows what the page drew
function live(o,n){if(o===document.activeElement)return;
 if(o.nodeName=='INPUT'&&(o.type=='checkbox'||o.type=='radio')){if(o.checked!==n.checked)o.checked=n.checked}
 else if(o.nodeName=='INPUT'||o.nodeName=='TEXTAREA'){if(o.value!==n.value)o.value=n.value}}
function node(o,n){if(o.nodeType!=1){if(o.nodeValue!==n.nodeValue)o.nodeValue=n.nodeValue;return}
 attrs(o,n);live(o,n);if(o.nodeName=='CANVAS'||o.nodeName=='TEXTAREA'&&o===document.activeElement)return;kids(o,n);
 if(o.nodeName=='K-SELECT'&&!kPickOpen()){var on=n.querySelector('option[selected]');if(on&&o.value!==on.value)o.value=on.value}}
function kids(o,n){var nk=Array.prototype.slice.call(n.childNodes),i=0;
 nk.forEach(function(c){while(o.childNodes[i]&&deco(o.childNodes[i]))i++;var cur=o.childNodes[i],m=null;
  if(cur&&same(cur,c))m=cur;
  else if(c.nodeType==1&&key(c)!='||')for(var j=i+1;j<o.childNodes.length;j++)if(same(o.childNodes[j],c)){m=o.childNodes[j];break}
  if(m){if(m!==cur)o.insertBefore(m,cur||null);node(m,c)}else o.insertBefore(c,cur||null);i=Array.prototype.indexOf.call(o.childNodes,m||c)+1});
 for(var k=o.childNodes.length-1;k>=i;k--){var x=o.childNodes[k];if(!deco(x))o.removeChild(x)}}
function calm(el){var pg=document.getElementById('pg');
 return pg&&el!==pg&&el.isConnected&&el.firstChild&&pg.contains(el)&&!el.closest('#modal,.msheet')}
Object.defineProperty(Element.prototype,'innerHTML',{configurable:true,enumerable:D.enumerable,get:D.get,set:function(h){
 if(h===''||h==null||this.namespaceURI!='http://www.w3.org/1999/xhtml'||!calm(this))return D.set.call(this,h);
 var tp=document.createElement('template');D.set.call(tp,h);kids(this,tp.content)}});
})();
function $$(s,r){return Array.prototype.slice.call((r||document).querySelectorAll(s))}
function esc(s){return String(s==null?'':s).replace(/[&<>"']/g,function(c){return{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]})}
// (3.50) a value inside a JS string inside an HTML attribute (onclick="f('…')"): the browser turns &#39; back into ',
// so the quote and the backslash are escaped for JS first, then the whole for HTML
function jsa(s){return esc(String(s==null?'':s).replace(/\\/g,'\\\\').replace(/'/g,"\\'").replace(/\n/g,'\\n').replace(/\r/g,'\\r').replace(/\u2028/g,'\\u2028').replace(/\u2029/g,'\\u2029'))}
// what just happened: done (green), a fault (e: red), or only a word on the way (e='i')
function toast(m,e){var x=$('#toast');x.innerHTML=ic(e=='i'?'info':e?'warn':'k310ok',18)+'<span dir="auto"></span>';x.lastChild.textContent=m;x.className=e=='i'?'i':e?'e':'g';x.style.display='flex';clearTimeout(x._t);x._t=setTimeout(function(){x.style.display='none'},e&&e!='i'?5000:2600)}
// a delete that leaves work on servers shows its progress (kdFollowRemoval)
var DELRX=/^\/api\/(tunnels\/servers\/[^/?]+|tunnels\/(?!servers|probe|cdntest)[^/?]+|servers\/[^/?]+|nodes\/[^/?]+|xray\/servers\/[^/?]+)(\?.*)?$/;
// (3.71) a page's own placeholder while its data comes: grey blocks, not a «Loading…» line
function skel(){return '<div class="kskel-page" role="status" aria-label="'+esc(t('Loading…'))+'"><i></i><i></i></div>'}
// (3.71) stale-while-revalidate for the pages: a page opened again shows the copy of its data read less than two
// minutes ago at once, the real request runs at the same time, and the page draws itself again when the answer
// differs. Only GETs a page makes while it opens are served from the copy; any change (POST, PUT, DELETE) drops
// every copy, so nothing saved ever shows its old value.
var SWR={};
// (3.72) the fresh answer only refreshes the copy: the page itself is never drawn a second time right after it opened
// (that second drawing made every page blink once and rebuilt the core tabs, which then slid back to the open one);
// the page's own refresh (15 s) shows the newer numbers in place
function swrFresh(p,pg,txt){SWR[p]={at:Date.now(),j:txt}}
// (3.72) a page part redrawn with exactly the HTML it already shows is left alone: rebuilding the same nodes every
// refresh made the panel blink (pictures, dots and bars drawn again, scroll and focus inside lost). Only inside the
// page (#pg), and only while nothing else changed that part since (its HTML is compared as the browser keeps it).
(function(){var d=Object.getOwnPropertyDescriptor(Element.prototype,'innerHTML');if(!d||!d.set||!d.get)return;
 var inPage=function(el){return el.isConnected&&el.closest&&!!el.closest('#pg')};
 Object.defineProperty(Element.prototype,'innerHTML',{configurable:true,enumerable:d.enumerable,get:d.get,set:function(v){var s=String(v);
  if(this.__kr===s&&inPage(this)&&d.get.call(this)===this.__kn)return;
  d.set.call(this,s);if(inPage(this)){this.__kr=s;this.__kn=d.get.call(this)}else this.__kr=undefined}})})();
function api(m,p,b,raw){var u=p;
 if(m=='GET'&&!raw&&!S.noSwr&&S.navAt&&Date.now()-S.navAt<400){var c=SWR[p];if(c&&Date.now()-c.at<120000){var pg=S.page;
  fetch(p,{headers:{'X-Kanki-Admin':'1'},credentials:'same-origin'}).then(function(r){return r.ok?r.text():null}).then(function(x){if(x!=null)swrFresh(p,pg,x)}).catch(function(){});
  try{return Promise.resolve(JSON.parse(c.j))}catch(e){delete SWR[p]}}}
 if(m!='GET')SWR={};
 // a tunnel server is made in Servers
 if(m=='POST'&&p=='/api/tunnels/servers'&&b&&!b.gre_ip&&!b.addr){p='/api/servers';b={name:b.name,loc:b.loc||'abroad',vpn:b.loc!='iran'};raw=undefined}
 // 3.68: the session is an HttpOnly cookie the page never sees; this header makes it count (another site cannot send it)
 var o={method:m,headers:{'X-Kanki-Admin':'1'},credentials:'same-origin'};
 if(b!==undefined&&!(b instanceof Blob)&&!(b instanceof ArrayBuffer)){o.headers['Content-Type']='application/json';o.body=JSON.stringify(b)}else if(b!==undefined)o.body=b;
 if(raw&&raw.headers)for(var k in raw.headers)o.headers[k]=raw.headers[k];
 var pr=fetch(p,o).then(function(r){if(r.status==401&&p!='/api/login'){logout(true);throw new Error('unauthorized')}
  if(raw&&raw.blob)return r.ok?r.blob().then(function(bl){return{blob:bl,name:((r.headers.get('content-disposition')||'').match(/filename="([^"]+)"/)||[])[1]}}):r.text().then(function(x){var j={};try{j=x?JSON.parse(x):{}}catch(e){j={error:x.slice(0,200)}}throw new Error(j.error||('HTTP '+r.status))});
  return r.text().then(function(x){var j;try{j=x?JSON.parse(x):{}}catch(e){j={error:x}}if(!r.ok){var er=new Error(j.error||('HTTP '+r.status));er.data=j;throw er}if(m=='GET'&&!raw&&x)SWR[p]={at:Date.now(),j:x};return j})});
 if(m=='DELETE'&&DELRX.test(u||''))pr.then(function(r){if(r&&r.removal)kdFollowRemoval(r.removal)},function(){});
 pr.then(function(){netNote(false)},function(e){if(isNetErr(e))netNote(true)});
 return pr}
// «weak connection»: a request did not reach the panel; the page keeps what it shows and the note goes
// with the next answer
function isNetErr(e){return e instanceof TypeError&&/fetch|network|load failed/i.test(e.message)}
function netNote(on){var el=document.getElementById('netnote');if(!on){if(el)el.remove();return}
 if(el)return;el=document.createElement('div');el.id='netnote';el.setAttribute('role','status');el.textContent=t('Weak connection to the panel: showing the last data, trying again…');document.body.appendChild(el)}
function fail(e){if(!e||e.message=='unauthorized')return;
 // a request that did not reach the panel: the «weak connection» note says it once, not a toast per request
 if(isNetErr(e)){netNote(true);return}
 // a page drawn after the admin already left it: nothing to tell
 if(e instanceof TypeError&&/of (null|undefined)/.test(e.message)){console.warn(e);return}
 toast(t(e.message||String(e)),1)}
// the clipboard API when the browser allows it, else (plain http, permission refused) the old select-and-copy
function copyOld(s){var a=document.createElement('textarea');a.value=s;a.setAttribute('readonly','');a.style.position='fixed';a.style.opacity='0';document.body.appendChild(a);a.select();var ok=false;try{ok=document.execCommand('copy')}catch(e){}a.remove();toast(ok?t('Copied'):t('Copy failed: select and copy it by hand'),!ok)}
function copy(s){s=String(s==null?'':s);if(navigator.clipboard&&window.isSecureContext)navigator.clipboard.writeText(s).then(function(){toast(t('Copied'))},function(){copyOld(s)});else copyOld(s)}
function bytes(n){n=+n||0;var u=['B','KB','MB','GB','TB'],i=0;while(n>=1024&&i<4){n/=1024;i++}return n.toFixed(i>=3?2:0)+' '+u[i]}
function gbtxt(g){g=+g||0;return g<1?Math.round(g*1024)+' MB':g.toFixed(2)+' GB'}
// the exact amount, unit by unit: "56 GB 69 MB 412 KB" (kb=false: without the KB)
// (3.71) one clean number with one unit: «12.19 GB», «193.4 MB», «739 KB»
function exactB(n){n=Math.max(0,+n||0);if(n>=1073741824)return N((n/1073741824).toFixed(2)+' GB');if(n>=1048576)return N((n/1048576).toFixed(1)+' MB');if(n>=1024)return N(Math.round(n/1024)+' KB');return N(Math.round(n)+' B')}
// money with thousand separators: «2,253,000 تومان»
function money(n){return N(Math.round(+n||0).toLocaleString('en-US'))+' '+t('Toman')}

// ---------------------------------------------------------------- numbers + Jalali (Shamsi) calendar
// (4.1) every number of the panel is in English digits, in both languages; Persian digits are only read (typed by hand)
var PD='۰۱۲۳۴۵۶۷۸۹',AD='٠١٢٣٤٥٦٧٨٩';
function N(x){return String(x==null?'':x)}
function unN(s){return String(s==null?'':s).replace(/[۰-۹]/g,function(d){return PD.indexOf(d)}).replace(/[٠-٩]/g,function(d){return AD.indexOf(d)})}
function dv(a,b){return Math.floor(a/b)}
function g2j(gy,gm,gd){var gdm=[0,31,59,90,120,151,181,212,243,273,304,334],gy2=gm>2?gy+1:gy,days=355666+365*gy+dv(gy2+3,4)-dv(gy2+99,100)+dv(gy2+399,400)+gd+gdm[gm-1],jy=-1595+33*dv(days,12053);
 days%=12053;jy+=4*dv(days,1461);days%=1461;if(days>365){jy+=dv(days-1,365);days=(days-1)%365}
 return [jy,days<186?1+dv(days,31):7+dv(days-186,30),1+(days<186?days%31:(days-186)%30)]}
function j2g(jy,jm,jd){jy+=1595;var days=-355668+365*jy+dv(jy,33)*8+dv(jy%33+3,4)+jd+(jm<7?(jm-1)*31:(jm-7)*30+186),gy=400*dv(days,146097);
 days%=146097;if(days>36524){days--;gy+=100*dv(days,36524);days%=36524;if(days>=365)days++}
 gy+=4*dv(days,1461);days%=1461;if(days>365){gy+=dv(days-1,365);days=(days-1)%365}
 var gd=days+1,leap=(gy%4==0&&gy%100!=0)||gy%400==0,sa=[0,31,leap?29:28,31,30,31,30,31,31,30,31,30,31],gm;
 for(gm=0;gm<13&&gd>sa[gm];gm++)gd-=sa[gm];return [gy,gm,gd]}
function p2(n){return (n<10?'0':'')+n}
// Jalali "1405/07/11" with the Persian texts, "2026-10-03" in English mode (+ " HH:MM")
// (3.71) every date and time of the panel is Tehran time (UTC+3:30, no summer time), the zone the server's schedules
// (nightly backup, nightly update) run in, whatever zone the browser is set to
var TZ_TEHRAN=12600;
function jdate(ts,time){if(!ts)return '—';var d=new Date((ts+TZ_TEHRAN)*1000),s;
 if(S.lang=='fa'){var j=g2j(d.getUTCFullYear(),d.getUTCMonth()+1,d.getUTCDate());s=j[0]+'/'+p2(j[1])+'/'+p2(j[2])}else s=d.getUTCFullYear()+'-'+p2(d.getUTCMonth()+1)+'-'+p2(d.getUTCDate());
 if(time)s+=' '+p2(d.getUTCHours())+':'+p2(d.getUTCMinutes());return N(s)}
function fmtDate(ts,withTime){return jdate(ts,withTime)}
// a date typed by hand, Jalali or not, with its HH:MM (Tehran time): 0 = none, NaN = not a date
function dateTs(s,hm){s=unN(s).trim();if(!s)return 0;var m=s.match(/^(\d{4})[\/\-.](\d{1,2})[\/\-.](\d{1,2})$/),h=unN(hm).trim().match(/^([01]?\d|2[0-3]):([0-5]\d)$/);if(!m||!h)return NaN;
 var y=+m[1],mo=+m[2],d=+m[3];if(mo<1||mo>12||d<1||d>31)return NaN;var g=y<1700?j2g(y,mo,d):[y,mo,d];return Date.UTC(g[0],g[1]-1,g[2],+h[1],+h[2])/1000-TZ_TEHRAN}
// how long ago, to the minute ("1 hour and 45 minutes ago"); a week or more: the date and time
// (3.71) the number first and the whole phrase isolated, so it never turns around inside a left-to-right box
// («2 ثانیه پیش», never «ثانیه پیش 2»); under 5 seconds «just now»
function bidi(x){return S.lang=='fa'?'\u2067'+x+'\u2069':x}
function ago(ts){if(!ts)return t('never');var s=Math.max(0,Math.floor(Date.now()/1000-ts));if(s<5)return t('just now');if(s<60)return bidi(N(s)+' '+t('seconds ago'));
 var u=function(n,one,many){return N(n)+' '+t(n==1?one:many)},d=Math.floor(s/86400),h=Math.floor(s%86400/3600),m=Math.floor(s%3600/60);
 if(s<3600)return bidi(u(m,'minute','minutes')+' '+t('ago'));
 if(s<86400)return bidi(u(h,'hour','hours')+(m?' '+t('and')+' '+u(m,'minute','minutes'):'')+' '+t('ago'));
 if(d<7)return bidi(u(d,'day','days')+(h?' '+t('and')+' '+u(h,'hour','hours'):'')+' '+t('ago'));
 return jdate(ts,true)}
// the same in one unit, for a card or a table («1 day ago», «5 hours ago»)
function agoS(ts){if(!ts)return t('never');var s=Math.max(0,Math.floor(Date.now()/1000-ts)),u=s<60?0:s<3600?[60,'minute','minutes']:s<86400?[3600,'hour','hours']:s<30*86400?[86400,'day','days']:null;
 if(u===0)return t('just now');if(!u)return jdate(ts);var n=Math.floor(s/u[0]);return bidi(N(n)+' '+t(n==1?u[1]:u[2])+' '+t('ago'))}
function leftTxt(ts){if(!ts)return t('Unlimited');var sec=ts-Date.now()/1000;if(sec<=0)return t('Expired');var d=Math.ceil(sec/86400);return sec<86400?t('less than a day'):N(d)+' '+t('days left')}

// ---------------------------------------------------------------- icons (stroke = currentColor)
var ICO={close:'<path d="M6 6l12 12M18 6L6 18"/>',
 search:'<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>',
 info:'<circle cx="12" cy="12" r="8.5"/><path d="M12 11.2v5M12 7.8v.01"/>',
 warn:'<path d="M12 4L2.8 19.5h18.4z"/><path d="M12 10v4.5M12 17v.01"/>',
 eye:'<path d="M2.5 12S6 5.8 12 5.8 21.5 12 21.5 12 18 18.2 12 18.2 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>',
 eyeoff:'<path d="M4 4l16 16M9.5 6.1A9.4 9.4 0 0 1 12 5.8c6 0 9.5 6.2 9.5 6.2a17 17 0 0 1-3 3.6M6.3 7.7A16.5 16.5 0 0 0 2.5 12S6 18.2 12 18.2a9.3 9.3 0 0 0 4.2-1"/><path d="M10 10.1a2.8 2.8 0 0 0 3.9 3.9"/>',
 clean:'<path d="M14.5 3.5l-3 7.5M7 11.5l9.5 3.8M6 13.5l-2.5 6 12 1.5 1.5-4.5z"/><path d="M8.5 20l1-3M12 20.5l.8-2.5"/>',
 dots:'<circle cx="12" cy="5" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="12" cy="19" r="1.3"/>',
 up:'<path d="M12 19V5M6 11l6-6 6 6"/>',
 minus:'<path d="M5 12h14"/>',
 arrow:'<path d="M4 12h16M14 6l6 6-6 6"/>',
 dice:'<rect x="4" y="4" width="16" height="16" rx="4"/><path d="M8.5 8.5v.01M15.5 8.5v.01M12 12v.01M8.5 15.5v.01M15.5 15.5v.01"/>',
 cloud:'<path d="M7 18.5a4.2 4.2 0 0 1-.6-8.35 6 6 0 0 1 11.5 1.2A3.7 3.7 0 0 1 17.3 18.5z"/>',
 lock:'<rect x="5" y="10.5" width="14" height="9.5" rx="2.5"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5"/>',
 health:'<path d="M3 12.5h4l2.2-6 4 12 2.3-6H21"/>',
 sync:'<path d="M4 9.5a8 8 0 0 1 14-3.2L20 8.5M20 4v4.5h-4.5M20 14.5a8 8 0 0 1-14 3.2l-2-2.2M4 20v-4.5h4.5"/>',
 braces:'<path d="M8.5 4.5c-2.2 0-2.7 1-2.7 2.7v2c0 1.5-.5 2.3-2.3 2.8 1.8.5 2.3 1.3 2.3 2.8v2c0 1.7.5 2.7 2.7 2.7M15.5 4.5c2.2 0 2.7 1 2.7 2.7v2c0 1.5.5 2.3 2.3 2.8-1.8.5-2.3 1.3-2.3 2.8v2c0 1.7-.5 2.7-2.7 2.7"/>',
 list:'<path d="M8.5 6.5H20M8.5 12H20M8.5 17.5H20M4.5 6.5v.01M4.5 12v.01M4.5 17.5v.01"/>',
 clock:'<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
 edit:'<path d="M4 20h4L19 9l-4-4L4 16v4z"/><path d="M14 6l4 4"/>',
 link:'<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
 key:'<circle cx="8" cy="15.5" r="4"/><path d="M11 12.5l8.5-8.5M16 7.5l3 3"/>',
 qr:'<rect x="3.5" y="3.5" width="6.5" height="6.5" rx="1.2"/><rect x="14" y="3.5" width="6.5" height="6.5" rx="1.2"/><rect x="3.5" y="14" width="6.5" height="6.5" rx="1.2"/><path d="M14 14h3v3M20.5 14v.01M14 20.5h3.5M20.5 17.5v3"/>',
 reset:'<path d="M4 12a8 8 0 1 0 2.6-5.9"/><path d="M4 4v4.5h4.5"/>',
 trash:'<path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12"/>',
 dl:'<path d="M12 4v10M8 10.5l4 4 4-4M5 19h14"/>',
 ext:'<path d="M14 5h5v5M19 5l-8 8M17 14v4a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1h4"/>',
 refresh:'<path d="M20 12a8 8 0 1 1-2.6-5.9"/><path d="M20 4v4.5h-4.5"/>',
 dash:'<rect x="3.5" y="3.5" width="7" height="8.5" rx="2"/><rect x="13.5" y="3.5" width="7" height="5.5" rx="2"/><rect x="13.5" y="12" width="7" height="8.5" rx="2"/><rect x="3.5" y="15.5" width="7" height="5" rx="2"/>',
 users:'<circle cx="9" cy="8.2" r="3.3"/><path d="M3.2 19.5c.4-3.3 2.7-5.2 5.8-5.2s5.4 1.9 5.8 5.2"/><path d="M15.6 5.2a3.2 3.2 0 0 1 0 6"/><path d="M17.4 14.6c2 .5 3.2 2.2 3.4 4.4"/>',
 nodes:'<rect x="3.5" y="4" width="17" height="6.5" rx="2.2"/><rect x="3.5" y="13.5" width="17" height="6.5" rx="2.2"/><path d="M7.2 7.25h.01M7.2 16.75h.01M11 7.25h6M11 16.75h6"/>',
 backup:'<ellipse cx="12" cy="6" rx="7.5" ry="3"/><path d="M4.5 6v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3V6"/><path d="M4.5 12v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3v-6"/>',
 security:'<path d="M12 3.4l7 2.8v5.3c0 4.4-2.9 7.7-7 9-4.1-1.3-7-4.6-7-9V6.2l7-2.8z"/><path d="M8.9 12.1l2.2 2.2 4-4.3"/>',
 settings:'<path d="M4 7h8.5M17.5 7H20M4 17h3M12 17h8"/><circle cx="15" cy="7" r="2.5"/><circle cx="9.5" cy="17" r="2.5"/>',
 logout:'<path d="M9.5 4H6.5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h3"/><path d="M15 8l4 4-4 4M19 12H9.5"/>',
 moon:'<path d="M20 14.2A8 8 0 1 1 9.8 4a6.6 6.6 0 0 0 10.2 10.2z"/>',
 plus:'<path d="M12 5v14M5 12h14"/>',
 check:'<path d="M5 12.5l4.2 4.2L19 7"/>',
 sel:'<rect x="4" y="4" width="16" height="16" rx="4.5"/><path d="M8.5 12.2l2.5 2.5 4.5-5"/>',
 image:'<rect x="3.5" y="4.5" width="17" height="15" rx="3"/><circle cx="9" cy="10" r="1.6"/><path d="M4 17l5-4.5 3.5 3 3-2.5 4.5 4"/>',
 chev:'<path d="M6 9l6 6 6-6"/>',
 logs:'<path d="M6 3.5h9l3.5 3.5v13.5H6z"/><path d="M15 3.5V7h3.5M9 11h6M9 14.5h6M9 18h4"/>',
 bell:'<path d="M6 16.5V11a6 6 0 1 1 12 0v5.5l1.5 2H4.5z"/><path d="M10 20.5a2 2 0 0 0 4 0"/>',
 globe:'<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.6 2.6 3.8 5.4 3.8 8.5S14.6 17.9 12 20.5C9.4 17.9 8.2 15.1 8.2 12S9.4 6.1 12 3.5z"/>',
 shield2:'<path d="M12 3.4l7 2.8v5.3c0 4.4-2.9 7.7-7 9-4.1-1.3-7-4.6-7-9V6.2l7-2.8z"/><path d="M9 12h6M12 9v6"/>',
 box:'<path d="M4 7.5l8-4 8 4v9l-8 4-8-4z"/><path d="M4 7.5l8 4 8-4M12 11.5v9"/>',
 copy:'<rect x="8.5" y="8.5" width="11.5" height="11.5" rx="2.5"/><path d="M15.5 8.5V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v7.5a2 2 0 0 0 2 2h2.5"/>',
 play:'<path d="M8 5.5v13l10.5-6.5z"/>',
 pause:'<path d="M8.5 5.5v13M15.5 5.5v13"/>',
 bot:'<rect x="4.5" y="8" width="15" height="11" rx="3.5"/><path d="M12 8V5"/><circle cx="12" cy="4" r="1.2"/><circle cx="9.3" cy="13.2" r="1.2"/><circle cx="14.7" cy="13.2" r="1.2"/><path d="M9.5 16.5h5M2.5 12.5v3M21.5 12.5v3"/>',
 traffic:'<path d="M4 19.5h16"/><path d="M7 16v-5M11 16V7M15 16v-7.5M19 16V4.5"/>',
 ports:'<path d="M9 3.5v4.5M15 3.5v4.5"/><path d="M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0z"/><path d="M12 17v3.5"/>',
 send:'<path d="M20.5 3.5L3.5 10.5l7 2.5 2.5 7z"/><path d="M10.5 13l5-5"/>',
 term:'<rect x="3.5" y="4.5" width="17" height="15" rx="3"/><path d="M7.5 9.5l3 2.5-3 2.5M12.5 15h4"/>',
 gift:'<rect x="4" y="9" width="16" height="11" rx="2"/><path d="M4 13h16M12 9v11"/><path d="M12 9c-2.5 0-4.5-1-4.5-2.7S9.6 3.8 12 9zM12 9c2.5 0 4.5-1 4.5-2.7S14.4 3.8 12 9z"/>',
 move:'<path d="M4 8h13.5l-3.5-3.5M20 16H6.5l3.5 3.5"/>',
 tunnel:'<path d="M3 19v-7a9 9 0 0 1 18 0v7"/><path d="M7.5 19v-6.5a4.5 4.5 0 0 1 9 0V19"/><path d="M1.5 19h21"/>',
 dns:'<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>',
 xray:'<path d="M13 2 4 14h7l-1 8 9-12h-7z"/>',
 game:'<path d="M6 11h4M8 9v4"/><circle cx="15.5" cy="12.5" r=".6"/><circle cx="17.5" cy="10.5" r=".6"/><path d="M7.5 6h9a5 5 0 0 1 4.8 6.3l-1 3.6a2.6 2.6 0 0 1-4.6.9L14.5 15h-5l-1.2 1.8a2.6 2.6 0 0 1-4.6-.9l-1-3.6A5 5 0 0 1 7.5 6z"/>',
 sun38:'<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M4.6 4.6l1.4 1.4M18 18l1.4 1.4M2.5 12h2M19.5 12h2M4.6 19.4L6 18M18 6l1.4-1.4"/>',
 k310sun:'<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M4.6 4.6l1.4 1.4M18 18l1.4 1.4M2.5 12h2M19.5 12h2M4.6 19.4L6 18M18 6l1.4-1.4"/>',
 k310ok:'<circle cx="12" cy="12" r="8.5"/><path d="M8.5 12.3l2.4 2.4 4.6-4.9"/>',
 pc:'<rect x="3.5" y="4.5" width="17" height="11" rx="2"/><path d="M8 19.5h8M12 15.5v4"/>',
 phone:'<rect x="7" y="3" width="10" height="18" rx="2.5"/><path d="M11 17.5h2"/>',
 cores:'<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M12 12l8-4.5M12 12v9M12 12L4 7.5"/>'
};
function ic(n,sz){sz=sz||18;return '<svg viewBox="0 0 24 24" width="'+sz+'" height="'+sz+'" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">'+ICO[n]+'</svg>'}
// logo: the uploaded image (Settings > Logo) or the first letter; cached so the login page can show it too
function logoOk(s){return /^data:image\/(png|jpeg|webp|gif|svg\+xml);base64,[A-Za-z0-9+\/=]+$/.test(s||'')}
// the built-in logo: a K made of one stem and two links that end in nodes
function kLogo(){return '<svg class="klogo" viewBox="0 0 64 64" aria-hidden="true"><rect x="2.5" y="2.5" width="59" height="59" rx="17" fill="url(#gLbg)" stroke="url(#gGold)" stroke-width="2.2"/>'+
 '<path d="M23 17v30M42 17.5L25.5 32.5 42.5 47" fill="none" stroke="url(#gGold)" stroke-width="6.5" stroke-linecap="round" stroke-linejoin="round"/>'+
 '<circle cx="43" cy="16.5" r="4.4" style="fill:var(--btn)"/><circle cx="43.5" cy="47.5" r="4.4" style="fill:var(--btn)"/></svg>'}
function curLogo(){var l=(S.me&&S.me.logo)||(S.me?'':lsGet('kk_logo'))||'';return logoOk(l)?l:''}
function logoCls(){return 'logo'+(curLogo()?' has-img':' svgl')}
function logoInner(letter){var l=curLogo();return l?'<img src="'+l+'" alt="">':kLogo()}

// the look and the language have one place: the button in the header, the sign-in page and Settings all go through these
function setTheme(v){S.theme=v=='light'?'light':'dark';lsSet('kk_theme',S.theme);applyLook()}
function setLang(v){S.lang=v=='en'?'en':'fa';lsSet('kk_lang',S.lang);applyLook()}
function applyLook(){document.documentElement.lang=S.lang;document.documentElement.dir=S.lang=='fa'?'rtl':'ltr';
 var b=document.body.classList;b.toggle('light',S.theme=='light');
 // (3.40) Kanki Glass: one gold, dark or light; the old colour variants are gone
 Array.prototype.slice.call(b).forEach(function(c){if(c.indexOf('c-')==0)b.remove(c)});
 b.add('kg');if($('#side'))b.add('ks');V37.drawLooks()}
function dl(blobRes){var a=document.createElement('a');a.href=URL.createObjectURL(blobRes.blob);a.download=blobRes.name||'download';document.body.appendChild(a);a.click();setTimeout(function(){URL.revokeObjectURL(a.href);a.remove()},2000)}

// ---------------------------------------------------------------- login
// nothing of a signed-in session outlives it: its timers, the copies of its pages' data, who was signed in
function endSession(){clearPageTimers();saveOff();SWR={};S.me=null}
function loginView(otp){endSession();$('#app').innerHTML='';document.body.className='';applyLook();
 var sun=function(){return ic(document.body.classList.contains('light')?'moon':'k310sun',17)};
 $('#app').innerHTML='<div class="login k310login"><i class="k310orb a"></i><i class="k310orb b"></i><div class="'+logoCls()+'">'+logoInner('K')+'</div><div class="k310brand">'+t('VPN management panel')+'</div>'+
 '<div class="card"><h3>'+esc(document.title)+'</h3><p class="k310sub">'+t('Sign in to continue')+'</p>'+
 '<label class="f">'+t('Username')+'</label><input id="lu" autocomplete="username" class="ltr">'+
 '<label class="f">'+t('Password')+'</label><input id="lp" type="password" autocomplete="current-password" class="ltr">'+
 '<div id="otpw" class="'+(otp?'':'hide')+'"><label class="f">'+t('2FA code')+'</label><input id="lo" inputmode="numeric" maxlength="6" class="ltr" autocomplete="one-time-code"></div>'+
 '<button class="btn" style="width:100%;margin-top:14px" id="lb">'+t('Login')+'</button>'+
 '<div class="row" style="justify-content:center;margin-top:10px"><button class="ib" id="ll" title="'+t('Language')+'" aria-label="'+t('Language')+'">'+(S.lang=='fa'?'EN':'FA')+'</button><button class="ib" id="lt" title="'+t('Light / dark')+'" aria-label="'+t('Light / dark')+'">'+sun()+'</button></div></div></div>';
 function go(){api('POST','/api/login',{username:$('#lu').value,password:$('#lp').value,otp:$('#lo').value}).then(function(){S.token='cookie';boot()}).catch(function(e){if(e.data&&e.data.need_otp){$('#otpw').classList.remove('hide');$('#lo').focus()}fail(e)})}
 $('#lb').onclick=go;$$('#lu,#lp,#lo').forEach(function(i){i.onkeydown=function(e){if(e.key=='Enter')go()}});
 $('#ll').onclick=function(){setLang(S.lang=='fa'?'en':'fa');loginView(!$('#otpw').classList.contains('hide'))};
 $('#lt').onclick=function(){setTheme(S.theme=='light'?'dark':'light');this.innerHTML=sun()};
}
function logout(silent){if(!silent&&S.token)api('POST','/api/logout').catch(function(){});S.token='';endSession();loginView()}

// ---------------------------------------------------------------- shell
var PAGES=[['dash','Dashboard','dash'],['users','Users','users'],['trials','Trials','users'],['vpn','VPN services','shield2'],['wg','WireGuard','shield2'],['awg','AmneziaWG','shield2'],['hy2','Hysteria2','shield2'],['nodes','Servers','nodes'],['xray','Xray','xray'],['tunnels','Tunnels','tunnel'],['traffic','Traffic & stats','traffic'],['firewall','Firewall','shield2'],['bots','Bots','bot'],['backup','Backup','backup'],['security','Security','security'],['settings','Settings','settings']];
function pgOf(k){for(var i=0;i<PAGES.length;i++)if(PAGES[i][0]==k)return PAGES[i];return PAGES[0]}
function decoratePh(){var ph=$('#pg .ph');if(!ph||ph.querySelector('.phi'))return;var d=ph.firstElementChild;if(!d||d.tagName!='DIV')return;
 var inner=document.createElement('div');while(d.firstChild)inner.appendChild(d.firstChild);
 var i=document.createElement('span');i.className='phi';i.innerHTML=ic(pgOf(S.page)[2],22);d.appendChild(i);d.appendChild(inner)}
window.addEventListener('hashchange',function(){if(!S.token||!S.me)return;
 // something here is not saved: stay, and ask first
 if(saveDirty()&&S.at&&location.hash!=S.at){var to=location.hash;history.replaceState(null,'',S.at);saveLeave(function(){location.hash=to});return}
 var h=(location.hash||'#dash').slice(1).split('/');S.at=location.hash;
 // moving between the tabs of the page already open: only the tab changes
 if(h[0]==S.page&&window['tab_'+S.page]&&$('#pg .ptabs')){S.sub=h[1]||'';saveOff();navMark(S.page,S.sub);window['tab_'+S.page](S.sub);return}route()});
// every refresh timer of a page; route() stops them all when another page opens
function clearPageTimers(){clearInterval(S.timer);clearInterval(S.timer2);clearInterval(S.timer3);clearInterval(S.timer4);clearInterval(S.timer5);if(window.TS&&TS.timer){clearInterval(TS.timer);TS.timer=0}}
// (3.71) how often a page reads its data again: the admin's choice, 15 s by default (the panel often runs on 1 GB of RAM)
function refreshMs(){return Math.max(5,(S.me&&+S.me.refresh)||15)*1000}
function autoRefresh(fn){clearInterval(S.timer);var sec=refreshMs()/1000;S.timer=setInterval(function(){if(!uiBusy()&&document.visibilityState=='visible')fn()},sec*1000)}
function boot(){api('GET','/api/me').then(function(me){S.token='cookie';S.me=me;lsSet('kk_logo',me.logo||'');if(me.panel_name)document.title=me.panel_name;
  if(!lsGet('kk_color')&&me.color)S.color=me.color;if(!lsGet('kk_lang')&&me.lang)S.lang=me.lang;if(!lsGet('kk_theme')&&me.theme)S.theme=me.theme;
  applyLook();shell();route()}).catch(function(e){if(e.message!='unauthorized')loginView()})}

