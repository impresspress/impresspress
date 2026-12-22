var SIGNED_IN_NOTICE_DELAY_MS=3000;
function leaveSignedIn(d){
  var home=(d&&d.default_redirect)||'/';
  window.location.href=document.getElementById('redirect').value||home;
  setTimeout(function(){
    document.querySelectorAll('[data-until-signed-in]').forEach(function(el){el.hidden=true});
    document.getElementById('signed-in').hidden=false;
    var message=document.getElementById('signed-in-message');
    message.hidden=false;
    message.textContent="You're signed in. If you opened a download, it may already have started.";
    var next=document.getElementById('signed-in-continue');
    next.setAttribute('href',home);
    next.focus();
  },SIGNED_IN_NOTICE_DELAY_MS);
}
