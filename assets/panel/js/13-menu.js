// ==================================================================== menu and sections
// the shell: a short menu of sections; a section with several pages shows them as tabs at the top.
// Also here: country flags, the AI writer of the smart channel, moving the panel to a new server.
(function(){
'use strict';

// ---------------------------------------------------------------- sections and menu
// [section key, label, icon, [[page, sub page, tab label], ...], menu group]
// (4.0) one section for one thing, all of them in sight: the tunnels, the cores and the firewall each have their own
// (4.1) the logs are at the bottom of the dashboard; what is sold is managed in the sales bot, which only connects here
var SECS=[
 ['home','Dashboard','dash',[['dash','','Dashboard'],['traffic','','Traffic']],'Overview'],
 ['users','Users','users',[['users','','Users'],['trials','','Trials']],'Customers'],
 ['servers','Servers','nodes',[['nodes','','Servers']],'Network'],
 ['tunnels','Tunnels','tunnel',[['tunnels','','Tunnels']],'Network'],
 ['cores','Cores','cores',[['vpn','','All cores'],['wg','','WireGuard'],['awg','','AmneziaWG'],['hy2','','Hysteria2'],['xray','status','Xray']],'Network'],
 ['firewall','Firewall','shield2',[['firewall','','Firewall']],'Network'],
 ['settings','Settings','settings',[['settings','','General'],['bots','','Bots'],['security','','Security'],['backup','','Backup & move']],'System']];
// the cores: their tabs carry a live dot
var CORES=['wg','awg','hy2','xray'];
function secOf(p){for(var i=0;i<SECS.length;i++)if(SECS[i][3].some(function(x){return x[0]==p}))return SECS[i];return SECS[0]}
window.V37={secOf:secOf,SECS:SECS,CORES:CORES,watchPg:watchPg,drawSecTabs:drawSecTabs};

// ---------------------------------------------------------------- the section bar
// One strip with the pages of a section, all of them alike; it scrolls inside itself and keeps the open one in sight (k-tabs).
function secTabsHtml(p){var s=secOf(p);if(s[3].length<2)return '';
 return '<k-tabs class="kcb" id="sectabs" data-p="'+p+'" role="tablist" aria-label="'+esc(t(s[1]))+'">'+
  s[3].map(function(x){var core=CORES.indexOf(x[0])>=0;return '<a role="tab" href="#'+x[0]+(x[1]?'/'+x[1]:'')+'"'+(core?' data-core="'+x[0]+'"':'')+(x[0]==p?' class="on" aria-selected="true"':'')+'>'+
   (core?'<i class="tdot" aria-hidden="true"></i>':'')+'<span>'+t(x[2])+'</span>'+(core?'<em class="vh"></em>':'')+'</a>'}).join('')+'</k-tabs>'}
// the bar of a section is built once and kept: a page that draws itself again gets the very same bar back (its dots too)
var TB=null;
function drawSecTabs(p){var pg=$('#pg');if(!pg)return;var old=$('#sectabs'),h=secTabsHtml(p),same=TB&&secOf(TB.dataset.p)[0]==secOf(p)[0];
 if(old&&(!h||old!==TB||!same)){old.remove()}
 if(!h){TB=null;return}
 if(!same){var d=document.createElement('div');d.innerHTML=h;TB=d.firstChild;coreDots(TB)}
 TB.dataset.p=p;if(pg.firstChild!==TB)pg.insertBefore(TB,pg.firstChild)}
// a live dot on each core: green running everywhere, yellow partly, red down, grey not set up
var CD={at:0,v:null},WORD={g:'Running',y:'Partly down',r:'Down',n:'Not set up'};
function coreDots(el){if(!el.querySelector('[data-core]'))return;var draw=function(v){$$('[data-core]',el).forEach(function(a){var st=v[a.dataset.core]||'n',i=a.querySelector('.tdot'),w=a.querySelector('em');
  i.className='tdot '+st;w.textContent=t(WORD[st]);a.title=t(WORD[st])})};
 if(CD.v&&Date.now()-CD.at<20000)return draw(CD.v);
 Promise.all([api('GET','/api/nodes').catch(function(){return []}),api('GET','/api/xray').catch(function(){return null})]).then(function(r){
  var nodes=r[0]||[],up=function(n){return n.id=='local'||n.online},num=function(x){return x!=null&&x!==''&&+x>0};
  var st=function(k){var l=nodes.filter(function(n){return num((n.info||{})[k])}),u=l.filter(up).length;return !l.length?'n':u==l.length?'g':u?'y':'r'};
  var v={wg:st('wg_port'),awg:st('awg_port'),hy2:st('hy2_port')};
  var xr=r[1];if(xr)v.xray=!xr.on?'r':xr.inbounds.some(function(x){return x.enabled&&!x.state})?'g':'y';
  CD={at:Date.now(),v:v};draw(v)})}
// a page that redraws itself (innerHTML) loses the tabs: put them back
var mo=null;
function watchPg(){var pg=$('#pg');if(!pg||pg._v37)return;pg._v37=1;if(mo)mo.disconnect();
 mo=new MutationObserver(function(){if(S&&S.page&&secOf(S.page)[3].length>1&&(!$('#sectabs')||pg.firstChild!=$('#sectabs')))drawSecTabs(S.page)});
 mo.observe(pg,{childList:true})}

// ---------------------------------------------------------------- flags
function flag(cc){cc=String(cc||'').toUpperCase();if(!/^[A-Z]{2}$/.test(cc))return '<span class="flg nf" aria-hidden="true">'+ic('globe',16)+'</span>';
 return '<span class="flg" title="'+cc+'">'+String.fromCodePoint(0x1F1E6+cc.charCodeAt(0)-65,0x1F1E6+cc.charCodeAt(1)-65)+'</span>'}
window.flagOf=flag;

})();

// ==================================================================== phone bar, night/day
// the look: night (pure black) and day (pure white) from one button in the top bar, the menu in
// groups, and on phones a bar of every section at the bottom.
(function(){
'use strict';
var V=V37;

// ---------------------------------------------------------------- menu: groups of what belongs together
// [section key, label, icon, [[page, sub page, tab label], ...], group]


// phones (3.48, as the owner liked it): every section in the bottom bar, one row that scrolls sideways inside itself;
// no «More» sheet. The open section is kept in sight.
window.navBar=function(){
 return '<nav class="kmb kmb2" id="mbar" aria-label="'+esc(t('Main menu'))+'">'+V.SECS.map(function(s){var f=s[3][0];
  return '<a href="#'+f[0]+'" data-p="'+f[0]+'" data-sec="'+s[0]+'">'+ic(s[2],20)+'<span>'+t(s[1])+'</span></a>'}).join('')+'</nav>'};
window.mbarShow=function(){var r=$('#mbar'),a=r&&r.querySelector('a.on');if(!a||r.scrollWidth<=r.clientWidth+1)return;
 var rr=r.getBoundingClientRect(),ar=a.getBoundingClientRect();if(ar.left<rr.left+24||ar.right>rr.right-24)r.scrollLeft+=(ar.left+ar.width/2)-(rr.left+rr.width/2)};


// ---------------------------------------------------------------- night / day in the top bar
// The top bar has only one button: night or day. The panel's colors are chosen in Settings ›
// Look, not in the bar.
function drawLooks(){var night=S.theme!='light',b=$('#thm');if(b){b.innerHTML=ic(night?'sun38':'moon',18);b.title=t(night?'Day':'Night');b.setAttribute('aria-label',b.title)}
 $$('[data-look]').forEach(function(x){var on=x.dataset.look==S.theme;x.classList.toggle('on',on);x.setAttribute('aria-pressed',on)})}
V.drawLooks=drawLooks;


// ---------------------------------------------------------------- the look
})();

