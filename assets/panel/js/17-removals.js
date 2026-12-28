// ==================================================================== what a delete left to do
// 3.13: a small card at the bottom lists every server's part of a delete, live: turning, done when that server confirmed
// it, or «off» (it does not answer: it is asked for 15 minutes more). It asks for three minutes; the rest goes on without it.
(function(){
'use strict';
var RM={},timer=0,started=0,LATE=180000;
var WHAT={tunnel:'Stop the tunnel and free its ports',server:'Remove everything and the server itself',node:'Remove the VPN services and close their ports',xray:'Remove Xray and close its ports'};
var KIND={tunnel:'Tunnel',server:'Server',node:'Server',xray:'Xray'};
var TAIL={done:'Removed',off:'Removed from the panel. The server itself does not answer: it is asked for 15 minutes to clean itself.',wait:'Removing…'};
function box(){var b=$('#kdrm');if(!b){b=document.createElement('div');b.id='kdrm';b.setAttribute('role','status');b.setAttribute('aria-live','polite');document.body.appendChild(b);b.onclick=function(e){if(e.target.closest('.kdrm-x'))close()}}return b}
function close(){var b=$('#kdrm');if(b){b.classList.remove('on');setTimeout(function(){if(!b.classList.contains('on'))b.remove()},350)}RM={};clearTimeout(timer);timer=0}
// draws the card; true when nothing is left to ask about
function draw(){var ids=Object.keys(RM);if(!ids.length)return true;var all=true,h='';
 ids.forEach(function(id){var r=RM[id].r;if(!r){all=false;return}
  h+='<div class="kdrm-g"><div class="kdrm-n">'+t(KIND[r.kind]||KIND.server)+' <b><bdi>'+esc(r.name)+'</bdi></b></div>'+(r.steps.length?r.steps.map(function(s){if(s.state!='done')all=false;
   return '<div class="kdrm-r '+esc(s.state)+'"><i></i><span><b><bdi>'+esc(s.name)+'</bdi></b> · '+t(WHAT[s.what]||WHAT.server)+'<em>'+t(TAIL[s.state]||TAIL.wait)+'</em></span></div>'}).join(''):'<div class="kdrm-r done"><i></i><span>'+t('Removed from the panel')+'</span></div>')+'</div>'});
 var late=Date.now()-started>LATE,b=box();b.className='on'+(all?' all':'');
 b.innerHTML='<div class="kdrm-h"><span class="kdrm-sp"></span><b>'+t(all?'Everything is removed':late?'The rest goes on in the background':'Removing from the servers…')+'</b><button type="button" class="ib kdrm-x" aria-label="'+esc(t('Close'))+'">'+ic('close',16)+'</button></div>'+h;
 return all||late}
function poll(){timer=0;var ids=Object.keys(RM);if(!ids.length)return;
 Promise.all(ids.map(function(id){return api('GET','/api/removals/'+encodeURIComponent(id)).then(function(r){if(RM[id])RM[id].r=r}).catch(function(e){console.warn(e);if(RM[id]&&!RM[id].r)delete RM[id]})})).then(function(){
  var fin=draw();if($('#kdrm.all'))timer=setTimeout(close,3500);else if(!fin)timer=setTimeout(poll,2000)})}
window.kdFollowRemoval=function(rid){if(!rid)return;if(!Object.keys(RM).length)started=Date.now();RM[rid]={r:null};clearTimeout(timer);timer=setTimeout(poll,600)};
})();
