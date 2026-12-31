// ==================================================================== users: the list
// One list of the users of every core: search, state, order, protocol and page size on top; a card has the name, what was
// used, the time left, the connections and three buttons (link, QR, edit). Free trials have their own page.
var PCOL={wg:'#1fa36b',awg:'#7c5cf0',hy2:'#d1497a',xray:'#e0a020'};
var SORTS={new:function(a,b){return b.id-a.id},old:function(a,b){return a.id-b.id},name:function(a,b){return a.username.toLowerCase()<b.username.toLowerCase()?-1:1},
 usage:function(a,b){return usageVal(b)-usageVal(a)},expiry:function(a,b){return expVal(a)-expVal(b)},seen:function(a,b){return (b.last_seen_ts||0)-(a.last_seen_ts||0)}};
function usageVal(u){return u.traffic_limit_gb>0?u.traffic_used_gb/u.traffic_limit_gb:-1}
function expVal(u){return u.expires_ts>0?u.expires_ts:9e15}
function hasP(u,p){return (','+u.protocols+',').indexOf(','+p+',')>=0}
function ustate(u){if(!u.enabled)return 'disabled';if(u.status!='Active')return 'finished';return 'active'}
// the state in words and its colour
function ustateOf(u){var s=ustate(u);return s=='active'?['g',t('Active')]:s=='finished'?['y',t(u.status=='Limited'?'Limited':'Expired')]:['r',t('Disabled')]}
function usage(u){var lim=u.traffic_limit_gb;return lim>0?Math.min(100,Math.round(100*u.traffic_used_gb/lim)):-1}
function findU(id){for(var i=0;i<S.users.length;i++)if(S.users[i].id==id)return S.users[i]}
// connected right now: [{p: protocol, s: server, cc: country, t: through Iran}]
function liveOf(u){return u.live||[]}
function isOn(u){return u.online_connections>0||liveOf(u).length>0}
function limTxt(u){return u.traffic_limit_gb>0?N(gbtxt(u.traffic_limit_gb)):t('Unlimited')}
// how many are connected, of how many may be: in this order in both languages
function connTxt(u){return '<span class="ltr">'+kTech(N(u.online_connections||0))+' / '+(u.max_connections?kTech(N(u.max_connections)):'<bdi>'+t('Unlimited')+'</bdi>')+'</span>'}
function daysTxt(ts){if(!ts)return t('Unlimited');var s=ts-Date.now()/1000;return s<=0?t('Expired'):s<86400?t('less than a day'):N(Math.ceil(s/86400))+' '+t('days')}

function pUsers(){S.size=+lsGet('kk_size2')||48;S.sort=lsGet('kk_sort')||'new';S.pf=S.pf||'all';S.filter=['online','offline','all','finished'].indexOf(S.goF)>=0?S.goF:'online';S.goF='';S.q=S.q||'';S.pg=1;S.sel={};S.selMode=false;
 var opt=function(a,cur){return a.map(function(x){return '<option value="'+x[0]+'"'+(x[0]==cur?' selected':'')+'>'+esc(x[1])+'</option>'}).join('')},tr=function(x){return [x[0],t(x[1])]},ib=function(id,icon,label,on){return '<button type="button" class="kib" id="'+id+'" title="'+esc(t(label))+'" aria-label="'+esc(t(label))+'"'+(on||'')+'>'+ic(icon,18)+'</button>'};
 $('#pg').innerHTML='<div class="ku">'+kuHead('users',t('Users'),'<span id="ucount"></span>',ib('selm','sel','Select',' aria-pressed="false"')+ib('rf','refresh','Refresh')+'<button type="button" class="btn" onclick="newUser()">'+ic('plus',16)+'<span>'+t('New user')+'</span></button>')+
  '<div class="ubar"><div class="srch">'+ic('search',17)+'<label class="vh" for="q">'+t('Search')+'</label><input id="q" type="search" autocomplete="off" placeholder="'+esc(t('Search by name or note…'))+'" value="'+esc(S.q)+'"><button type="button" class="ib" id="qx"'+(S.q?'':' hidden')+' aria-label="'+esc(t('Clear'))+'">'+ic('close',15)+'</button></div>'+
   '<div class="ufilt" id="ust" role="group" aria-label="'+esc(t('Status'))+'"></div>'+
   '<div class="usel"><k-select id="srt" aria-label="'+esc(t('Sort'))+'">'+opt([['new','Newest'],['old','Oldest'],['name','Name'],['usage','Most used'],['expiry','Nearest expiry'],['seen','Last seen']].map(tr),S.sort)+'</k-select><k-select id="pf" aria-label="'+esc(t('Protocol'))+'">'+opt([['all',t('All protocols')]].concat(CORE4),S.pf)+'</k-select></div></div>'+
  '<div class="selbar" id="selbar" hidden><label><input type="checkbox" id="sall"><span>'+t('Select all')+' (<span id="sallc">0</span>)</span></label></div>'+
  '<div class="uchips" id="ul">'+skel()+'</div><div class="pager2" id="pager"></div>'+
  '<div class="bulk" id="bulk" role="toolbar" hidden aria-label="'+esc(t('Selected users'))+'"><span class="cnt" id="bcnt" aria-live="polite"></span><div class="bulk-a">'+[['enable','Enable'],['disable','Disable'],['reset','Reset traffic'],['extend','Extend'],['delete','Delete','bd']].map(function(x){return '<button type="button" class="b2 '+(x[2]||'')+'" data-b="'+x[0]+'">'+t(x[1])+'</button>'}).join('')+'</div><button type="button" class="ib" data-b="clear" aria-label="'+esc(t('Clear selection'))+'">'+ic('close',16)+'</button></div></div>';
 var again=function(){S.pg=1;pruneSel();drawUsers()};
 $('#q').oninput=function(){S.q=this.value;$('#qx').hidden=!this.value;again()};
 $('#qx').onclick=function(){$('#q').value='';S.q='';this.hidden=true;again();$('#q').focus()};
 $('#pf').onchange=function(){S.pf=this.value;again()};
 $('#srt').onchange=function(){S.sort=this.value;lsSet('kk_sort',S.sort);S.pg=1;drawUsers()};
 $('#rf').onclick=loadUsers;
 $('#selm').onclick=function(){S.selMode=!S.selMode;if(!S.selMode)S.sel={};this.classList.toggle('on',S.selMode);this.setAttribute('aria-pressed',S.selMode);drawUsers()};
 $('#sall').onchange=function(){var all=this.checked;filtered().forEach(function(u){if(all)S.sel[u.id]=1;else delete S.sel[u.id]});drawUsers()};
 $('#ust').onclick=function(e){var b=e.target.closest('[data-f]');if(!b)return;S.filter=b.dataset.f;again();drawStats()};
 $('#ul').onkeydown=function(e){if((e.key=='Enter'||e.key==' ')&&e.target.classList.contains('uchip')){e.preventDefault();e.target.click()}};
 $('#ul').onclick=function(e){var q=e.target.closest('[data-q]'),b=e.target.closest('[data-id]');
  if(e.target.closest('[data-a=new]'))return newUser();if(e.target.closest('[data-a=all]')){S.filter='all';S.pf='all';S.q='';route();return}if(e.target.closest('[data-a=again]'))return loadUsers();if(!b)return;var id=+b.dataset.id,u=findU(id);if(!u)return;
  if(S.selMode){if(S.sel[id])delete S.sel[id];else S.sel[id]=1;b.classList.toggle('sel',!!S.sel[id]);drawSelBar(filtered());drawBulk();return}
  if(!q)return editUser(id);if(q.dataset.q=='link')copy(u.link||u.code);else if(q.dataset.q=='edit')userEditModal(id);else editUser(id,'link')};
 $('#pager').onclick=function(e){var b=e.target.closest('[data-pg]');if(b&&!b.disabled){S.pg=+b.dataset.pg;drawUsers();window.scrollTo(0,0)}};
 $('#pager').onchange=function(e){if(e.target.id=='psz'){S.size=+e.target.value;lsSet('kk_size2',S.size);S.pg=1;drawUsers()}};
 $('#bulk').onclick=function(e){var b=e.target.closest('[data-b]');if(b)bulkDo(b.dataset.b)};
 loadUsers();api('GET','/api/nodes').then(function(n){S.nodes=n}).catch(fail);autoRefresh(loadUsers)}
function loadUsers(){return api('GET','/api/users').then(function(l){S.users=l;
  var live={};l.forEach(function(u){live[u.id]=1});Object.keys(S.sel).forEach(function(k){if(!live[k])delete S.sel[k]});drawStats();drawUsers()})
 .catch(function(e){var el=$('#ul');if(el&&!el.querySelector('.uchip')){el.className='';el.innerHTML=kEmpty('warn',t('The list of users could not be read'),'','<button type="button" class="b2" data-a="again">'+t('Try again')+'</button>')}fail(e)})}
// the page opens on who is online; the numbers are of the whole list. Every account is online or offline, and one that
// cannot connect (expired, out of volume, switched off) is «Finished»
function drawStats(){if(!$('#ust'))return;var l=S.users,c=[['g',l.filter(isOn).length,'Online','online'],['n',l.filter(function(u){return !isOn(u)}).length,'Offline','offline'],['',l.length,'All','all'],['y',l.filter(function(u){return ustate(u)!='active'}).length,'Finished','finished']];
 $('#ust').innerHTML=c.map(function(x){return '<button type="button" aria-pressed="'+(S.filter==x[3])+'" class="uf-b'+(S.filter==x[3]?' on':'')+'" data-f="'+x[3]+'">'+(x[0]?'<span class="dot '+x[0]+'"></span>':'')+'<span>'+t(x[2])+'</span><b>'+N(x[1])+'</b></button>'}).join('')}
function filtered(){var q=S.q.trim().toLowerCase(),f=S.filter;
 return S.users.filter(function(u){return !(q&&(u.username+' '+u.notes+' '+(u.tg_id||'')).toLowerCase().indexOf(q)<0)&&!(S.pf!='all'&&!hasP(u,S.pf))&&(f=='online'?isOn(u):f=='offline'?!isOn(u):f=='all'?true:ustate(u)!='active')}).sort(SORTS[S.sort]||SORTS.new)}
function pruneSel(){var ok={};filtered().forEach(function(u){ok[u.id]=1});Object.keys(S.sel).forEach(function(k){if(!ok[k])delete S.sel[k]})}
function drawUsers(){var el=$('#ul');if(!el)return;var list=filtered(),pages=Math.max(1,Math.ceil(list.length/S.size));S.pg=Math.max(1,Math.min(pages,S.pg));
 el.className=list.length?'uchips'+(S.selMode?' selmode':''):'';
 el.innerHTML=list.length?list.slice((S.pg-1)*S.size,S.pg*S.size).map(uchip).join(''):!S.users.length?kEmpty('users',t('No users yet'),'','<button type="button" class="btn" data-a="new">'+ic('plus',16)+'<span>'+t('Create the first user')+'</span></button>'):
  kEmpty('users',t(S.filter=='online'&&!S.q&&S.pf=='all'?'Nobody is connected right now':'No match'),'','<button type="button" class="b2" data-a="all">'+t('Show all')+'</button>');
 drawPager(pages);drawSelBar(list);drawBulk();
 $('#ucount').innerHTML=N(S.users.length)+' '+t('users total')+(list.length!=S.users.length?' · '+N(list.length)+' '+t('match'):'')}
function drawSelBar(list){var c=$('#sall');if(!c)return;var n=list.filter(function(u){return S.sel[u.id]}).length;$('#selbar').hidden=!S.selMode;c.checked=n>0&&n==list.length;c.indeterminate=n>0&&n<list.length;$('#sallc').textContent=N(list.length)}
function drawBulk(){var b=$('#bulk');if(!b)return;var n=Object.keys(S.sel).length;b.hidden=!n;$('#bcnt').textContent=N(n)+' '+t('selected')}
function drawPager(pages){var el=$('#pager'),h='',nums=[],i;
 if(pages>1){for(i=1;i<=pages;i++){if(i==1||i==pages||Math.abs(i-S.pg)<=1)nums.push(i);else if(nums[nums.length-1]!=='…')nums.push('…')}
  h='<div class="pg-n"><button type="button" class="b2" data-pg="'+(S.pg-1)+'" '+(S.pg<=1?'disabled':'')+'>'+t('Prev')+'</button>'+nums.map(function(n){return n==='…'?'<span class="dots">…</span>':'<button type="button" class="b2'+(n==S.pg?' on':'')+'" data-pg="'+n+'">'+N(n)+'</button>'}).join('')+'<button type="button" class="b2" data-pg="'+(S.pg+1)+'" '+(S.pg>=pages?'disabled':'')+'>'+t('Next')+'</button></div>'}
 el.innerHTML=h+'<k-select id="psz" aria-label="'+esc(t('per page'))+'">'+[24,48,96,200].map(function(n){return '<option value="'+n+'"'+(n==S.size?' selected':'')+'>'+N(n)+' '+t('per page')+'</option>'}).join('')+'</k-select>'}
// what a user is connected with: one mark per protocol, the flag of the server's exit country, and a small Iran flag when
// it goes through a tunnel
function liveBadges(lv){var by={},order=[];lv.forEach(function(c){if(!by[c.p]){by[c.p]=[];order.push(c.p)}by[c.p].push(c)});
 return order.slice(0,3).map(function(p){var fl='',seen={};by[p].forEach(function(c){var k=(c.cc||'')+(c.t?'+':'');if(seen[k])return;seen[k]=1;
   if(c.cc)fl+='<span class="lvf">'+flagOf(c.cc)+'</span>';if(c.t)fl+='<span class="lvf lvir">'+flagOf('IR')+'</span>'});
  return '<i dir="ltr" style="--pc:'+(PCOL[p]||'#888')+'">'+esc(protoName(p))+(fl?' '+fl:'')+'</i>'}).join('')}
function uchip(u){var st=ustateOf(u),on=isOn(u),lv=liveOf(u),raw=usageVal(u),pct=raw<0?0:Math.min(100,Math.round(raw*100)),nm=esc(u.username),btn=function(q,icon,label){return '<button type="button" class="ib" data-q="'+q+'" title="'+esc(label)+'" aria-label="'+esc(label)+' · '+nm+'">'+ic(icon,17)+'</button>'};
 return '<div class="uchip uc st-'+ustate(u)+(S.sel[u.id]?' sel':'')+'" role="button" tabindex="0" data-id="'+u.id+'" aria-label="'+nm+'">'+
  '<div class="uc-h"><span class="tick">'+ic('check',13)+'</span><span class="dot '+(on?'g':'')+'" title="'+esc(t(on?'Online':'Offline'))+'"></span><b class="nm ltr">'+nm+'</b>'+tierCrown(u.tier)+'<span class="sp"></span>'+(st[0]=='g'?'<span class="uc-left">'+daysTxt(u.expires_ts)+'</span>':kBadge(st[1],st[0]))+'</div>'+
  '<div class="uc-u"><span class="uc-bar'+(raw>=1?' full':raw>=.8?' warm':'')+'" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="'+pct+'"><i style="width:'+(raw<0?0:Math.max(2,pct))+'%"></i></span><b class="tech">'+(raw<0?'—':N(Math.min(999,Math.round(raw*100)))+'%')+'</b></div>'+
  '<div class="uc-m"><span>'+kTech(N(gbtxt(u.traffic_used_gb)))+' '+t('of')+' '+(u.traffic_limit_gb>0?kTech(limTxt(u)):limTxt(u))+'</span><span title="'+esc(t('Connections'))+'">'+ic('users',13)+connTxt(u)+'</span></div>'+
  '<div class="uc-f"><span class="uc-p">'+(lv.length?liveBadges(lv):u.last_seen_ts?t('Last online')+' '+agoS(u.last_seen_ts):t('Never connected'))+'</span><span class="uc-a">'+btn('link',u.link?'link':'key',t(u.link?'Copy link':'Copy the login code'))+btn('qr','qr',t('QR code'))+btn('edit','edit',t('Edit'))+'</span></div></div>'}

// ---- actions on one user, and on the chosen ones
function resetU(id){confirmDo(function(){api('POST','/api/users/'+id+'/reset').then(function(){toast(t('Done'));return loadUsers()}).catch(fail)},t('The used volume of this user starts again from zero.'))}
function delU(id){var u=findU(id);confirmDo(function(){api('DELETE','/api/users/'+id).then(function(){closeModal();toast(t('Done'));return loadUsers()}).catch(fail)},t('Delete the user {n}? Its configs stop working at once.').replace('{n}',u?u.username:''))}
function bulkDo(a){var ids=Object.keys(S.sel).map(Number);if(a=='clear'){S.sel={};drawUsers();return}if(!ids.length)return;if(a=='extend')return bulkExtend(ids);
 var run=function(){api('POST','/api/bulk/users',{ids:ids,action:a}).then(function(){S.sel={};toast(t('Done'));return loadUsers()}).catch(fail)},n=function(x){return t(x).replace('{n}',N(ids.length))};
 if(a=='delete')confirmDo(run,n('Delete {n} users? Their configs stop working at once.'));else if(a=='reset')confirmDo(run,n('The used volume of {n} users starts again from zero.'));else if(a=='disable')confirmDo(run,n('Disable {n} users? They are cut off until you enable them again.'));else run()}
function bulkExtend(ids){modal(mhead(t('Extend'),N(ids.length)+' '+t('selected'))+'<div class="setf in">'+inField('x_d',t('Days to add'),{val:30,num:1})+inField('x_g',t('GB to add'),{val:0,dec:1})+'</div>'+mfoot('x_go',t('Extend')));
 $('#x_go').onclick=function(){var d=+$('#x_d').value,g=+$('#x_g').value,me=this;if(!(d>=0&&g>=0&&Math.floor(d)==d&&d+g>0))return toast(t('Enter days or GB'),1);me.disabled=true;
  api('POST','/api/bulk/users',{ids:ids,action:'extend',days:d,gb:g}).then(function(){closeModal();S.sel={};toast(t('Done'));return loadUsers()}).catch(function(e){me.disabled=false;fail(e)})}}
