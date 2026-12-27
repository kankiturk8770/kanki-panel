// ==================================================================== live traffic of the panel's own network card
// One buffer for the whole panel (the dashboard and «Traffic» show the same line), one point every two seconds. Time goes
// left to right; until enough points came, the part that was not measured yet is only a dashed base line.
var NET={last:null,rx:[],tx:[],at:[],min:30,max:60,every:2000,pt:null};
function pc(u,tt){return tt>0?Math.max(0,Math.min(100,100*u/tt)):0}
function rate(b){b=+b||0;var u=['B/s','KB/s','MB/s','GB/s'],i=0;while(b>=1024&&i<3){b/=1024;i++}return (i==0||b>=100?Math.round(b):b.toFixed(b>=10?1:2))+' '+u[i]}
// one more reading: gives the two speeds now, or null when there is nothing to compare it with yet
function netPush(l){var p=NET.last;NET.last=l;if(!p||l.ts<=p.ts)return null;var ms=l.ts-p.ts,sec=ms/1000;
 // back after a long pause (another page, a sleeping phone): the old points are not of the last two minutes any more
 if(ms>NET.every*5){NET.rx=[];NET.tx=[];NET.at=[]}
 NET.rx.push(Math.max(0,(l.net_rx-p.net_rx)/sec));NET.tx.push(Math.max(0,(l.net_tx-p.net_tx)/sec));NET.at.push(l.ts);
 ['rx','tx','at'].forEach(function(k){if(NET[k].length>NET.max)NET[k].shift()});
 return {rx:NET.rx[NET.rx.length-1],tx:NET.tx[NET.tx.length-1]}}
// a round top for the scale: 1, 2 or 5 times a power of ten of its unit
function netTop(v){var u=1024;while(v>=1000*u)u*=1024;var x=v/u,k=.1;while(k*10<x)k*=10;return Math.max(1024,[1,2,5,10].filter(function(m){return m*k>=x})[0]*k*u)}
// bare: the two speeds are written somewhere else on the page (#n_rx, #n_tx)
function netChart(bare){var grad=function(k){return '<linearGradient id="nch_'+k+'" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="var(--ch-'+k+')" stop-opacity=".28"/><stop offset="1" stop-color="var(--ch-'+k+')" stop-opacity="0"/></linearGradient>'};
 return '<div class="nch" id="nch"><div class="nch-h"><span class="a"><i></i>'+t('Download')+(bare?'':' <b class="tech" id="n_rx">—</b>')+'</span><span class="b"><i></i>'+t('Upload')+(bare?'':' <b class="tech" id="n_tx">—</b>')+'</span></div>'+
  '<div class="nch-m"><div class="nch-y tech" aria-hidden="true"><span></span><span></span><span></span></div><div class="nch-p" role="img" aria-label="'+esc(t('Download and upload of the last two minutes'))+'">'+
   '<svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"><defs>'+grad('a')+grad('b')+'</defs><path class="g" d="M0 .5H100M0 50H100"/><path class="g base"/><path class="fa"/><path class="fb"/><path class="la"/><path class="lb"/></svg>'+
   '<i class="nch-c" hidden></i><div class="nch-t" hidden></div></div></div>'+
  '<div class="nch-x" aria-hidden="true"><span></span><span></span><span>'+t('now')+'</span></div></div>'}
function netWire(){var p=$('#nch .nch-p'),at=function(e){var r=p.getBoundingClientRect();NET.pt=Math.max(0,Math.min(1,(e.clientX-r.left)/r.width));netDraw()},off=function(){NET.pt=null;netDraw()};
 NET.pt=null;p.onpointermove=at;p.onpointerdown=at;p.onpointerleave=off;p.onpointercancel=off;netDraw()}
function netAgo(s){return s>=60&&s%60==0?t(s==60?'{n} minute ago':'{n} minutes ago').replace('{n}',N(s/60)):t('{n} seconds ago').replace('{n}',N(s))}
function netDraw(){var box=$('#nch');if(!box)return;var n=NET.rx.length,cap=Math.max(NET.min,n),top=netTop(Math.max.apply(null,NET.rx.concat(NET.tx,[1])));
 var x=function(i){return (cap-n+i)/(cap-1)*100},y=function(v){return 99.5-v/top*99},put=function(s,d){$(s,box).setAttribute('d',d)};
 var line=function(l){return l.map(function(v,i){return (i?'L':'M')+x(i).toFixed(2)+' '+y(v).toFixed(2)}).join('')};
 [['a',NET.rx],['b',NET.tx]].forEach(function(s){var d=n?line(s[1]):'';put('.l'+s[0],d);put('.f'+s[0],n>1?d+'L100 99.5L'+x(0).toFixed(2)+' 99.5Z':'')});
 put('.base','M0 99.5H'+(n?x(0).toFixed(2):100));
 var ys=$$('.nch-y span',box),xs=$$('.nch-x span',box),all=Math.round((cap-1)*NET.every/1000/10)*10;
 ys[0].textContent=rate(top);ys[1].textContent=rate(top/2);ys[2].textContent='0';xs[0].textContent=netAgo(all);xs[1].textContent=netAgo(all/2);
 $('#n_rx').textContent=n?rate(NET.rx[n-1]):'—';$('#n_tx').textContent=n?rate(NET.tx[n-1]):'—';
 // the reading under the finger or the pointer
 var c=$('.nch-c',box),tp=$('.nch-t',box),i=NET.pt==null||!n?-1:Math.max(0,Math.min(n-1,Math.round(NET.pt*(cap-1))-(cap-n)));
 c.hidden=tp.hidden=i<0;if(i<0)return;
 c.style.left=x(i)+'%';tp.style.left=x(i)+'%';tp.classList.toggle('l',x(i)>55);
 tp.innerHTML='<span class="a"><i></i><b class="tech">'+rate(NET.rx[i])+'</b></span><span class="b"><i></i><b class="tech">'+rate(NET.tx[i])+'</b></span><small>'+(i==n-1?t('now'):netAgo(Math.round((NET.at[n-1]-NET.at[i])/1000)))+'</small>'}
