(function () {
  'use strict';
  const $ = s => document.querySelector(s);
  const titles = ['Preflight','Gate','Archive','Inspect','Export','Validate','Upload','Record'];
  const durations = [2,58,115,5,18,10,6,1];
  const apps = [
    {name:'Echo', bundle:'dev.theiskaa.echo', repo:'porthole', scheme:'Mobile', version:'0.1.0', next:2378, archive:'Echo.xcarchive', sampleCommit:'1047aca', legacy:[[2377,'f9eeb9f','Dec 19'],[2277,'764bb1d','Dec 18']]},
    {name:'OpenTranscribe', bundle:'xyz.opentranscribe', repo:'opentranscribe', scheme:'Runner', version:'0.6.0', next:36, archive:'OpenTranscribe.xcarchive', sampleCommit:'f54aa82', legacy:[[35,'2354505','Dec 18']]}
  ];
  function seed() {
    return {
      project:0, selected:[2378,36], step:2, folders:['~/dev/projects'], imported:false,
      runs:[
        [{build:2378,state:'checked',commit:apps[0].sampleCommit},...legacy(0)],
        [{build:36,state:'failed',commit:apps[1].sampleCommit},...legacy(1)]
      ]
    };
  }
  function legacy(index) {
    return apps[index].legacy.map(([build,commit,date])=>({build,commit,date,state:'legacy'}));
  }
  let data;
  try { data = JSON.parse(sessionStorage.getItem('lift-design-v1')) || seed(); } catch { data = seed(); }
  const save = () => {try {sessionStorage.setItem('lift-design-v1', JSON.stringify(data));} catch {}};
  const app = () => apps[data.project];
  const runs = () => data.runs[data.project];
  const run = () => runs().find(item=>item.build===data.selected[data.project]);
  const dialog = $('#dialog');
  let closed = false;
  let messageTimeout;
  const escape = s => String(s).replace(/[&<>"']/g, c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
  const clock = seconds => Math.floor(seconds/60)+':'+String(seconds%60).padStart(2,'0');
  const running = r => r.state==='checking'||r.state==='shipping';
  const tone = r => ({failed:'failed',cancelled:'waiting',checking:'running',shipping:'running',checked:'good',uploaded:'good',legacy:'good'})[r.state];
  const status = r => ({failed:'Inspect failed',cancelled:'Cancelled',checking:'Checking',shipping:'Shipping',checked:'Checked',uploaded:'Uploaded',legacy:'Uploaded'})[r.state];
  const badge = r => `<span class="tag ${tone(r)}"><i class="dot"></i>${status(r)}</span>`;
  function checkpoints(r) {
    if(r.state==='checked') return 4;
    if(r.state==='failed') return 3;
    if(r.state==='uploaded') return 8;
    return r.at ?? 0;
  }
  function stepState(r,i) {
    const at=checkpoints(r);
    if(i<at) return 'done';
    if(i===at && running(r)) return 'active';
    if(i===at && r.state==='failed') return 'error';
    return 'pending';
  }
  function setNotice(message) {
    $('#notice').textContent=message;
    clearTimeout(messageTimeout);
    messageTimeout=setTimeout(()=>$('#notice').textContent='',3100);
  }
  function projectNav() {
    $('#count').textContent=apps.length;
    $('#projects').innerHTML=apps.map((a,i)=>`<button data-project="${i}" aria-current="${i===data.project}"><i class="nav-point"></i>${a.name}</button>`).join('');
  }
  function detail(r,i) {
    const state=stepState(r,i);
    const label={pending:'Waiting',done:'Passed',active:'Running',error:'Failed'}[state];
    const descriptions=[
      'Check the selected checkout and release inputs.', 'Run the checks declared by the project.',
      'Build the release archive with Xcode.', 'Read the archive and verify its contents.',
      'Export the inspected archive for distribution.', 'Validate the exported IPA with Apple.',
      'Send the validated IPA to App Store Connect.', 'Store the upload receipt with this run.'
    ];
    const logs=[
      [`Commit ${r.commit} · clean checkout`, `Resolved ${app().version} (${r.build})`],
      [data.project?'./tool/checks.sh':'sh internal/scripts/check.sh','Project checks passed'],
      [`xcodebuild archive  ·  ${app().scheme} / Release`,`generic/platform=iOS`,`${app().archive}`],
      [`${app().bundle}  ${app().version} (${r.build})`,'Bundle identity and debug symbols match'],
      ['xcodebuild -exportArchive', 'Distribution signature verified'],
      ['IPA checksum verified', 'Validation completed'],
      ['Upload request recorded','Delivery receipt received'],
      [`Saved build ${r.build} and commit ${r.commit}`,'Awaiting Apple processing']
    ];
    let lines=logs[i];
    if(state==='error') lines=['Expected embedded extension:', 'xyz.opentranscribe.RecorderActivity', 'Extension missing in archive.'];
    if(state==='pending') lines=['Waiting for this step to start.'];
    if(state==='active') lines=[lines[0],'In progress…'];
    return `<div class="caption">Step output · ${label}</div><h3 class="step-title">${titles[i]}</h3><p class="detail-desc">${descriptions[i]}</p><pre>${lines.map(escape).join('\n')}</pre>`;
  }
  function timeline(r) {
    const scale=durations.reduce((a,b)=>a+b,0);
    let start=0;
    const rows=titles.map((t,i)=>{
      const s=stepState(r,i), left=start/scale*100;start+=durations[i];
      const icon={done:'✓',active:'◉',pending:'·',error:'×'}[s];
      return `<button class="stage ${s}" data-step="${i}" aria-pressed="${i===data.step}" aria-label="${t}, ${({done:'passed',active:'running',pending:'waiting',error:'failed'})[s]}"><span class="stage-state">${icon}</span><span class="stage-label">${t}</span><span class="track">${s==='pending'?'':`<i class="bar" style="left:${left}%;width:${durations[i]/scale*100}%"></i>`}</span><span class="time">${s==='pending'?'—':s==='active'?'live':clock(durations[i])}</span></button>`;
    }).join('');
    return `<div class="run-grid"><section class="timeline"><div class="panel-title"><h3>Run timeline</h3><span class="tiny">${checkpoints(r)} / 8 passed</span></div>${rows}<div class="axis"><span>0:00</span><span>${clock(Math.floor(scale/2))}</span><span>${clock(scale)}</span></div></section><section class="step-detail" aria-label="Selected step">${detail(r,data.step)}</section></div>`;
  }
  function historyRows() {
    return runs().map(r=>`<tr aria-current="${r===run()}"><td><button data-run="${r.build}" aria-label="View build ${r.build}">${r.build}</button></td><td class="mono">${app().version}</td><td class="mono">${r.commit}</td><td>${r.state==='legacy'?'Imported receipt':'Preview run'}</td><td><span class="status-inline ${tone(r)}">${status(r)}</span></td></tr>`).join('');
  }
  function render() {
    save(); if(closed) return;
    projectNav();
    const a=app(),r=run();
    const active=runs().some(running);
    const action=r.state==='checked' ? '<button class="btn primary" data-action="ship">Ship checked build ↗</button>' : running(r)?'<button class="btn" data-action="cancel">Cancel run</button>':'';
    $('#main').innerHTML=`<div class="topline"><span>Release workspace</span><span class="mono"><i class="dot good"></i> Design preview</span></div>
      <div class="project-head"><div><h1>${a.name}</h1><p class="path">${a.bundle} &nbsp;·&nbsp; ~/${'dev/projects/'+a.repo}</p></div>
      <div class="actions"><button class="btn ${action?'':'primary'}" data-action="check" ${active?'disabled':''}>Check build</button>${action}</div></div>
      <section class="run" aria-label="Selected run"><header class="run-head"><div class="run-name"><h2>Build ${r.build}</h2>${badge(r)}</div><span class="tiny">${a.version} &nbsp;·&nbsp; ${r.commit}</span></header>
      ${r.state==='legacy'?`<div class="receipt"><h3>Imported upload receipt</h3><p>This release was recorded on ${r.date}, 2026. Its legacy record includes an upload receipt, version, build, and commit.</p><span class="tiny">Step timings weren’t recorded.</span></div>`:timeline(r)}</section>
      <div class="history-head"><h2>Run history</h2><span class="tiny">${runs().length} runs</span></div><div class="history-wrap"><table class="history"><thead><tr><th>Build</th><th>Version</th><th>Commit</th><th>Source</th><th>Status</th></tr></thead><tbody>${historyRows()}</tbody></table></div>`;
  }
  function modal(title,body) {
    $('#dialog-title').textContent=title;$('#dialog-body').innerHTML=body;
    if(!dialog.open) dialog.showModal();
  }
  function library() {
    const folders=data.folders.map(path=>`<div class="dialog-row"><span class="mono">${escape(path)}</span><span class="tiny">Saved root</span></div>`).join('');
    modal('Project library',`<p>Saved folders are scanned for Lift projects and Codemagic workflows.</p>${folders}
      <div class="actions"><button class="btn" data-action="folder">Add folder</button></div><div class="dialog-row"><span>OpenTranscribe · iOS TestFlight</span><button class="btn" data-action="import">${data.imported?'View draft':'Preview import'}</button></div><p class="tiny">Sample source · 292fadd / codemagic.yaml</p>`);
  }
  function previewImport() {
    modal('Import iOS TestFlight',`<p>OpenTranscribe · <code>292fadd / codemagic.yaml</code></p>
      <div class="dialog-row"><b>Repo commands</b><span class="mono">pub get · checks · fetch whisper</span></div>
      <div class="dialog-row"><b>Apple destination</b><span class="mono">TestFlight</span></div>
      <div class="dialog-row"><b>Local setup</b><span class="waiting">Apple profile · STORAGE_KEY</span></div>
      <div class="dialog-row"><b>PR checks</b><span>Separate workflow</span></div>
      <p>Review the signing changes and connect the local credentials before shipping.</p>
      <div class="actions"><button class="btn" data-action="library">Back</button><button class="btn primary" data-action="draft" ${data.imported?'disabled':''}>${data.imported?'Draft saved':'Save preview draft'}</button></div>`);
  }
  function start() {
    if(runs().some(running)) return;
    const a=app(),build=Math.max(...runs().map(r=>r.build),a.next-1)+1;
    const r={build,commit:a.sampleCommit,state:'checking',at:0,started:Date.now()};
    runs().unshift(r);data.selected[data.project]=build;data.step=0;render();setNotice('Preview check started.');
  }
  function advance() {
    let changed=false;
    data.runs.flat().forEach(r=>{
      if(!running(r)) return;
      const shipping=r.state==='shipping';
      const at=(shipping?4:0)+Math.min(4,Math.floor((Date.now()-r.started)/1500));
      if(r.at===at) return;
      r.at=at;
      if(at===(shipping?8:4)) r.state=shipping?'uploaded':'checked';
      if(r===run()) data.step=Math.min(7,running(r)?at:at-1);
      changed=true;
    });
    if(changed) render();
  }
  function onAction(action) {
    switch(action) {
      case 'dismiss': dialog.close();break;
      case 'library': library(); break;
      case 'import': previewImport(); break;
      case 'draft': data.imported=true;save();previewImport();break;
      case 'folder':
        modal('Add projects folder','<form id="folder-form"><label>Folder path<input name="path" placeholder="~/work" required autocomplete="off"></label><p class="tiny">This preview stores the path for this tab. A production scan reads the selected folder on your Mac.</p><div class="actions"><button class="btn primary">Save folder</button></div></form>'); break;
      case 'check': start(); break;
      case 'ship':
        if(run().state!=='checked') return;
        modal('Ship checked build',`<p>${app().name} ${app().version} (${run().build}) to TestFlight.</p><div class="dialog-row"><span>Checked archive</span><code>${app().archive}</code></div><div class="dialog-row"><span>Commit</span><code>${run().commit}</code></div><div class="actions"><button class="btn" data-action="dismiss">Back</button><button class="btn primary" data-action="confirm-ship">Simulate upload</button></div>`);break;
      case 'confirm-ship':
        if(run().state!=='checked') return;
        Object.assign(run(),{state:'shipping',at:4,started:Date.now()});data.step=4;dialog.close();render();break;
      case 'cancel':
        if(!running(run())) return;
        modal('Cancel this run?',`<p>Stop build ${run().build}. Its completed steps stay in the history.</p><div class="actions"><button class="btn" data-action="dismiss">Keep running</button><button class="btn primary" data-action="confirm-cancel">Cancel preview run</button></div>`);break;
      case 'confirm-cancel':
        if(!running(run())) return;
        if(run().state==='shipping' && checkpoints(run())>=6) { dialog.close();setNotice('Upload has started. The preview will finish recording it.');break; }
        run().state='cancelled';dialog.close();render();break;
      case 'close':
        closed=true;$('#shell').hidden=true;
        modal('Dashboard closed','<p>Active preview runs continue. Reopen to reconnect.</p><div class="actions"><button class="btn primary" data-action="reopen">Reopen dashboard</button></div>');break;
      case 'reopen': closed=false;$('#shell').hidden=false;dialog.close();advance();render();break;
    }
  }
  dialog.addEventListener('close',()=>{if(closed){closed=false;$('#shell').hidden=false;advance();render();}});
  document.addEventListener('click',event=>{
    const b=event.target.closest('button'); if(!b || b.disabled) return;
    if(b.dataset.action) {onAction(b.dataset.action);return;}
    if(b.dataset.project!==undefined){data.project=Number(b.dataset.project);data.step=run().state==='failed'?3:2;render();return;}
    if(b.dataset.step!==undefined){data.step=Number(b.dataset.step);render(); $(`[data-step="${data.step}"]`).focus({preventScroll:true});return;}
    if(b.dataset.run!==undefined){data.selected[data.project]=Number(b.dataset.run);data.step=Math.min(7,Math.max(0,checkpoints(run())-(running(run())||run().state==='failed'?0:1)));render();$(`[data-run="${b.dataset.run}"]`).focus({preventScroll:true});}
  });
  document.addEventListener('submit',event=>{
    if(event.target.id!=='folder-form')return;event.preventDefault();
    const path=new FormData(event.target).get('path').trim();
    if(!path){event.target.elements.path.focus();return;}
    if(!data.folders.includes(path))data.folders.push(path);
    save();library();
  });
  advance();render();setInterval(advance,400);
})();
