var productWizardStep=1;
var productWizardVariableIndex=0;
var productWizardComponentIndex=0;
// Set while a check or a save is on its way: the buttons are off.
var productWizardBusy=false;
// The button that had the keyboard focus when they were turned off.
var productWizardPressed=null;
// Set once a save is complete and the browser is on its way to the next page.
var productWizardFinished=false;
// Whether leaving the page would lose something typed.
var productWizardDirty=false;
// The offer in words, from the server's last check: what the review shows.
var productWizardReview=null;
// The draft an unfinished save already created, and the ids of the offers it
// wrote there. A retry carries on with them instead of making others; how they
// stand and what they charge is the server's to say. `unansweredSlug` and
// `unansweredOffer` are the web address and the pricing of a create that got no
// usable answer, so the server may hold one whose id never arrived.
var productWizardDraft=productWizardNoDraft();
function productWizardNoDraft(){return {productId:'',offerIds:[],unansweredSlug:'',unansweredOffer:null}}

function wizardById(id){return document.getElementById(id)}
function productWizardTemplate(){
  var selected=document.querySelector('input[name="product_template"]:checked');
  return selected?selected.value:'simple_product';
}
function productWizardIsSubscription(){return productWizardTemplate().indexOf('subscription')!==-1}
function productWizardIsConfigurable(){return productWizardTemplate().indexOf('configurable')===0}
// A refusal about one field carries it as `focus`, so whoever shows the
// message can put it there. `wizardAt` names the field for a parser that only
// sees the text.
function wizardRefuse(message,field){throw Object.assign(new Error(message),{focus:field})}
function wizardAt(field,read){try{return read()}catch(error){if(!error.focus)error.focus=field;throw error}}
// The text of `field` as a request sends it: without the spaces around it.
// The field is left showing exactly that, so what is checked, by this script
// or by the browser, is what is sent and what the author sees.
function wizardFieldText(field){var text=field.value.trim();if(text!==field.value)field.value=text;return text}
// Show `message` at `field`, on the step that holds it, or above the steps
// when it is about no one field.
function productWizardShowError(message,field){
  var step=field&&field.closest('[data-wizard-step]');
  if(step){productWizardShowStep(Number(step.dataset.wizardStep),{field:field,message:message});return}
  productWizardClearErrors(wizardById('product-wizard-form'));
  var error=wizardById('product-wizard-error');
  error.textContent=message;error.hidden=false;error.scrollIntoView({block:'center'});
}
// Show `message` under `field` and go there, opening the closed sections it
// is in: a field in one cannot take focus.
function wizardFieldError(field,message){
  for(var details=field.closest('details');details;details=details.parentElement.closest('details'))details.open=true;
  var text=document.createElement('p');
  text.className='form-error';text.id=field.id+'-error';text.setAttribute('role','alert');text.textContent=message;
  field.setAttribute('aria-invalid','true');field.setAttribute('aria-describedby',text.id);
  field.insertAdjacentElement('afterend',text);
  field.focus({preventScroll:true});field.scrollIntoView({block:'center'});
}
function wizardClearFieldErrors(scope){
  scope.querySelectorAll('.form-error').forEach(function(text){text.remove()});
  scope.querySelectorAll('[aria-invalid="true"]').forEach(function(field){field.removeAttribute('aria-invalid');field.removeAttribute('aria-describedby')});
}
function productWizardClearErrors(scope){
  var error=wizardById('product-wizard-error');error.textContent='';error.hidden=true;
  wizardClearFieldErrors(scope);
}
// An edit answers the errors beside it: those of its price row, customer
// field or group of optional fields, else of its step. A limit is often
// fixed from its other end, so not only the edited field's own.
function productWizardEdited(field){
  productWizardDirty=true;
  productWizardClearErrors(field.closest('.offer-row,.products-form-grid,[data-wizard-step]')||wizardById('product-wizard-form'));
}
function productWizardSlug(value){
  return value.toLowerCase().normalize('NFKD').replace(/[\u0300-\u036f]/g,'').replace(/[^a-z0-9]+/g,'-').replace(/^-+|-+$/g,'').slice(0,wizardById('wizard-slug').maxLength).replace(/-+$/,'');
}
// The most a billing interval may count depends on its unit, so each unit's
// option carries it and `wizardIntervalCount` reads the chosen one's. The count
// field's `max` is only the browser's hint.
function wizardIntervalChanged(select){wizardById(select.dataset.countField).max=select.selectedOptions[0].dataset.maxCount}
function wizardIntervalCount(select){return wizardWholeNumber(wizardById(select.dataset.countField),'Every',select.selectedOptions[0].dataset.maxCount)}
// Show the fields the picked template uses. It writes nothing into them.
function productWizardShowTemplateFields(){
  var subscription=productWizardIsSubscription();
  var configurable=productWizardIsConfigurable();
  document.querySelectorAll('[data-subscription-field]').forEach(function(el){el.hidden=!subscription});
  document.querySelectorAll('[data-one-time-field]').forEach(function(el){el.hidden=subscription});
  document.querySelectorAll('[data-simple-pricing]').forEach(function(el){el.hidden=configurable});
  wizardById('wizard-advanced-pricing').hidden=!configurable;
}
// Start a configurable template off with an input and the two price rows that
// use it. Rows the author already has are left as they are, in either list:
// the three belong together.
function productWizardSeedTemplateRows(){
  if(!productWizardIsConfigurable()||wizardById('wizard-variables').children.length>0||wizardById('wizard-components').children.length>0)return;
  addWizardVariable({key:'quantity',label:'Quantity',kind:'integer',required:true,minimum:'1',maximum:'100',step:'1'});
  addWizardComponent({key:'base',label:'Base price',amount_type:'fixed',amount:'0.00',required:true});
  addWizardComponent({key:'quantity',label:'Quantity',amount_type:'per_unit',amount:'0.00',input:'quantity',required:true});
}
// A template has been picked: by the author, or by the page for a new product.
function productWizardTemplatePicked(){productWizardShowTemplateFields();productWizardSeedTemplateRows()}
// Show `step` and put the keyboard focus on it: at the field of `refusal`
// (`field`, `message`) when that is why it is shown, else on its heading, from
// where Tab enters its first control.
function productWizardShowStep(step,refusal){
  productWizardDisplayStep(step);
  if(refusal){wizardFieldError(refusal.field,refusal.message);return}
  var heading=document.querySelector('[data-wizard-step="'+productWizardStep+'"] h2');
  heading.tabIndex=-1;heading.focus({preventScroll:true});heading.closest('[data-wizard-step]').scrollIntoView({block:'start'});
}
function productWizardDisplayStep(step){
  productWizardStep=Math.max(1,Math.min(5,step));
  document.querySelectorAll('[data-wizard-step]').forEach(function(el){el.hidden=Number(el.dataset.wizardStep)!==productWizardStep});
  // The current step is `aria-current="step"`; a finished one shows its
  // check mark. Only the colour classes are swapped, so the pill keeps the
  // layout classes the page rendered it with.
  document.querySelectorAll('[data-wizard-indicator]').forEach(function(el){
    var current=Number(el.dataset.wizardIndicator);
    el.classList.remove('badge-primary','badge-success','badge-secondary');
    el.classList.add(current===productWizardStep?'badge-primary':current<productWizardStep?'badge-success':'badge-secondary');
    if(current===productWizardStep)el.setAttribute('aria-current','step');
    else el.removeAttribute('aria-current');
    var check=el.querySelector('.wizard-step-check');
    if(check)check.hidden=current>=productWizardStep;
  });
  wizardById('wizard-previous').hidden=productWizardStep===1;
  wizardById('wizard-next').hidden=productWizardStep===5;
  wizardById('wizard-save-draft').hidden=productWizardStep!==5;
  wizardById('wizard-publish').hidden=productWizardStep!==5;
  if(productWizardStep===5)renderProductWizardReview();
  productWizardClearErrors(wizardById('product-wizard-form'));
}
// Ask the server whether it would accept everything up to `step`, and show the
// first refusal at its field. The browser only refuses what it cannot turn
// into a request; every limit is the server's, from the same code its create
// endpoints run.
async function productWizardCheckStep(step){
  productWizardClearErrors(wizardById('product-wizard-form'));
  try{
    var body={product:productWizardProduct()};
    if(step>=3)body.offer=step===3?productWizardPricing():buildProductWizardOffer();
    var checked=await productWizardCheck(body);
    // A later step's field is not up for judgement yet.
    var problem=checked.problems.find(function(problem){
      var field=productWizardFieldFor(problem.field);
      return !field||Number(field.closest('[data-wizard-step]').dataset.wizardStep)<=step;
    });
    if(problem){
      productWizardShowError(problem.message,productWizardFieldFor(problem.field));
      if(problem.draft_id)productWizardOfferDraft(problem.draft_id,body.product.slug);
      return false;
    }
    productWizardReview=checked.review;return true;
  }catch(error){productWizardShowError(error.message,error.focus);return false}
}
// Ask about `body`, as an update of the draft an earlier save left. When that
// draft has been deleted since, it is forgotten and `body` is a new product.
async function productWizardCheck(body){
  var ask=function(id){return productWizardRequest(window.__productWizardConfig.check_url,'POST',id?Object.assign({product_id:id},body):body)};
  if(!productWizardDraft.productId)return ask();
  try{return await ask(productWizardDraft.productId)}
  catch(error){
    if(error.status!==404)throw error;
    productWizardDraft=productWizardNoDraft();productWizardShowDraft();
    wizardById('product-wizard-draft-gone').hidden=false;
    return ask();
  }
}
// The web address `slug` belongs to one of the user's own drafts: link to it
// beside the error. When an unanswered create here sent that address, and the
// fields still give it, the draft may be the one it made, so the user may also
// carry on with it. The choice is theirs, by the age the error states: an
// older draft at that address looks the same.
function productWizardOfferDraft(id,slug){
  var text=wizardById('wizard-slug-error'),link=document.createElement('a');
  link.href=window.__productWizardConfig.detail_base_url+encodeURIComponent(id);link.target='_blank';link.rel='noopener';link.textContent='Open the draft';
  text.append(' ',link);
  if(slug!==productWizardDraft.unansweredSlug||slug!==productWizardAddress())return;
  var resume=document.createElement('button');
  resume.type='button';resume.className='btn btn--secondary btn--sm';resume.dataset.action='pw-continue-draft';resume.dataset.draftId=id;resume.textContent='Continue with that draft';
  text.append(' ',resume);
}
function productWizardContinueDraft(id){
  if(productWizardBusy)return;
  productWizardDraft=Object.assign(productWizardNoDraft(),{productId:id});
  productWizardShowDraft();return productWizardNext();
}
// The field a member of the check request came from, or undefined.
function productWizardFieldFor(path){
  var fields={'product.name':'wizard-name','product.slug':'wizard-slug','product.currency':'wizard-currency','offer.currency':'wizard-currency','offer.name':'wizard-name','offer.recurring_interval':'wizard-interval','offer.interval_count':'wizard-interval-count','offer.checkout.minimum_total_minor':'wizard-minimum-total','offer.checkout.maximum_total_minor':'wizard-maximum-total','offer.checkout.trial_days':'wizard-trial-days','offer.checkout.collect_shipping_address':'wizard-shipping-address','offer.checkout.allowed_shipping_countries':'wizard-shipping-countries','offer.checkout.shipping_options':'wizard-shipping-options'};
  var id=fields[path.replace(/\[\d+\]$/,'')];
  if(id)return wizardById(id);
  if(path.indexOf('offer.components')===0&&path!=='offer.components'&&!productWizardIsConfigurable())return wizardById('wizard-price');
  return wizardRowFieldFor(path.replace(/^offer\./,''));
}
// The field of the offer editor's rows a member of the offer came from, e.g.
// `variables.nights.maximum` or `components[1].key`; undefined when the rows
// have none for it.
function wizardRowFieldFor(path){
  var parts=/^(variable|component)s(?:\.(\w+)|\[(\d+)\])\.(.+)$/.exec(path);
  if(!parts)return undefined;
  var kind=parts[1],rows=Array.from(document.querySelectorAll('[data-'+kind+'-row]'));
  var row=parts[3]?rows[Number(parts[3])]:rows.find(function(row){return row.querySelector('[data-'+kind+'-key]').value.trim()===parts[2]});
  if(!row)return undefined;
  var members=kind==='variable'
    ?{key:'variable-key',label:'variable-label',allowed_values:'variable-options',minimum:'variable-min',maximum:'variable-max',step:'variable-step',maximum_length:'variable-length',default_value:'variable-default'}
    :{key:'component-key',label:'component-label',condition:'condition-input',amount:'component-amount','amount.base_amount_minor':'component-base','amount.units_per_package':'component-package-size','amount.input':'component-input','amount.prices':'component-details','amount.tiers':'component-details'};
  var member=members[parts[4]];
  if(parts[4]==='amount'&&['lookup','graduated','volume'].indexOf(row.querySelector('[data-component-type]').value)!==-1)member='component-details';
  if(parts[4]==='condition'&&row.querySelector('[data-component-condition]').value==='advanced_preserved')member='component-condition';
  return member&&row.querySelector('[data-'+member+']');
}
// Turn the wizard's buttons off while the server is asked, and on again. A
// button loses the keyboard focus when it is turned off, so it gets it back
// unless something else has taken it since.
function productWizardSetBusy(busy){
  var buttons=['wizard-previous','wizard-next','wizard-save-draft','wizard-publish'].map(wizardById);
  if(busy)productWizardPressed=buttons.find(function(button){return button===document.activeElement})||null;
  productWizardBusy=busy;
  buttons.forEach(function(button){button.disabled=busy});
  if(!busy&&productWizardPressed&&!productWizardPressed.hidden&&document.activeElement===document.body)productWizardPressed.focus({preventScroll:true});
}
async function productWizardNext(){
  if(productWizardBusy||productWizardStep===5)return;
  var step=productWizardStep;productWizardSetBusy(true);
  try{if(step===1||await productWizardCheckStep(step))productWizardShowStep(step+1)}finally{productWizardSetBusy(false)}
}
function productWizardPrevious(){if(!productWizardBusy)productWizardShowStep(productWizardStep-1)}

// One row of the offer editor, cloned from the `<template>` the page renders
// once (`offer_row_templates` in pages.rs), so the row's markup has one
// writer. Each `id` and `label[for]` in the template is a stem; the clone's
// get `-{index}` so every row's labels name its own fields.
function wizardCloneRow(templateId,index){
  var row=wizardById(templateId).content.firstElementChild.cloneNode(true);
  row.querySelectorAll('[id]').forEach(function(el){el.id=el.id+'-'+index});
  row.querySelectorAll('label[for]').forEach(function(label){label.htmlFor=label.htmlFor+'-'+index});
  return row;
}
function addWizardVariable(seed){
  seed=seed||{};var row=wizardCloneRow('wizard-variable-row',productWizardVariableIndex++);
  row.querySelector('[data-variable-key]').value=seed.key||'';
  row.querySelector('[data-variable-label]').value=seed.label||'';
  row.querySelector('[data-variable-kind]').value=seed.kind||'integer';
  row.querySelector('[data-variable-min]').value=seed.minimum||'';
  row.querySelector('[data-variable-max]').value=seed.maximum||'';
  row.querySelector('[data-variable-step]').value=seed.step||'';
  row.querySelector('[data-variable-options]').value=(seed.allowed_values||[]).join(', ');
  row.querySelector('[data-variable-visibility]').value=seed.visibility||'public';
  row.querySelector('[data-variable-default]').value=seed.default_value===undefined||seed.default_value===null?'':Array.isArray(seed.default_value)?seed.default_value.join(', '):String(seed.default_value);
  row.querySelector('[data-variable-length]').value=seed.maximum_length||'';
  row.querySelector('[data-variable-help]').value=seed.help_text||'';
  row.querySelector('[data-variable-required]').checked=seed.required!==false;
  wizardVariableKindChanged(row);
  wizardById('wizard-variables').appendChild(row);
}

function wizardVariableKindChanged(row){
  var kind=row.querySelector('[data-variable-kind]').value,numeric=kind==='integer'||kind==='number',dated=kind==='date'||kind==='date_time',choices=kind==='select'||kind==='multi_select';
  var minimum=row.querySelector('[data-variable-min]'),maximum=row.querySelector('[data-variable-max]'),defaultInput=row.querySelector('[data-variable-default]');
  row.querySelector('[data-variable-min-wrap]').hidden=!(numeric||dated);row.querySelector('[data-variable-max-wrap]').hidden=!(numeric||dated);row.querySelector('[data-variable-step-wrap]').hidden=!numeric;row.querySelector('[data-variable-options-wrap]').hidden=!choices;row.querySelector('[data-variable-length-wrap]').hidden=kind!=='text';
  minimum.type=kind==='date'?'date':kind==='date_time'?'datetime-local':'text';maximum.type=minimum.type;defaultInput.type=minimum.type;
  minimum.inputMode=numeric?'decimal':'';maximum.inputMode=numeric?'decimal':'';
}

function addWizardComponent(seed){
  seed=seed||{};var row=wizardCloneRow('wizard-component-row',productWizardComponentIndex++);
  row.querySelector('[data-component-key]').value=seed.key||'';
  row.querySelector('[data-component-label]').value=seed.label||'';
  row.querySelector('[data-component-description]').value=seed.description||'';
  row.querySelector('[data-component-type]').value=seed.amount_type||'fixed';
  row.querySelector('[data-component-amount]').value=seed.amount===undefined?'0.00':seed.amount;
  row.querySelector('[data-component-input]').value=seed.input||'';
  row.querySelector('[data-component-base]').value=seed.base_amount||'0.00';
  row.querySelector('[data-component-package-size]').value=seed.units_per_package||'1';
  row.querySelector('[data-component-rounding]').value=seed.rounding||'up';
  row.querySelector('[data-component-details]').value=seed.details||'';
  row.querySelector('[data-component-condition]').value=seed.condition||'always';
  if(seed.preserved_condition){row.dataset.preservedCondition=JSON.stringify(seed.preserved_condition);row.querySelector('[data-component-condition]').querySelector('[value="advanced_preserved"]').hidden=false;row.querySelector('[data-component-condition]').value='advanced_preserved'}
  if(seed.preserved_quantity)row.dataset.preservedQuantity=JSON.stringify(seed.preserved_quantity);
  if(seed.preserved_metadata)row.dataset.preservedMetadata=JSON.stringify(seed.preserved_metadata);
  row.querySelector('[data-condition-input]').value=seed.condition_input||'';
  row.querySelector('[data-condition-value]').value=seed.condition_value||'';
  row.querySelector('[data-component-required]').checked=seed.required!==false;
  wizardById('wizard-components').appendChild(row);
}

function wizardCurrencyExponent(currency){
  var zero=['BIF','CLP','DJF','GNF','JPY','KMF','KRW','MGA','PYG','RWF','UGX','VND','VUV','XAF','XOF','XPF'];
  var three=['BHD','JOD','KWD','OMR','TND'];
  return zero.indexOf(currency)!==-1?0:three.indexOf(currency)!==-1?3:2;
}
function wizardMoneyToMinor(raw,currency){
  raw=String(raw).trim();currency=String(currency).trim().toUpperCase();
  if(!/^[A-Z]{3}$/.test(currency))throw new Error('Currency must be a three-letter ISO code.');
  if(!/^\+?(?:\d+(?:\.\d*)?|\.\d+)$/.test(raw))throw new Error('Amounts must be non-negative plain decimal numbers.');
  raw=raw.replace(/^\+/,'');var parts=raw.split('.');var whole=parts[0]||'0';var fraction=parts[1]||'';var exponent=wizardCurrencyExponent(currency);
  if(fraction.length>exponent&&/[^0]/.test(fraction.slice(exponent)))throw new Error('Amount has more than '+exponent+' decimal places for '+currency+'.');
  fraction=fraction.slice(0,exponent).padEnd(exponent,'0');
  var multiplier=BigInt(10)**BigInt(exponent);var minor=BigInt(whole)*multiplier+BigInt(fraction||'0');
  if(minor>BigInt(Number.MAX_SAFE_INTEGER))throw new Error('Amount is too large.');
  return Number(minor);
}
// An amount read from one form field: an empty field asks for an amount,
// and either refusal carries the field (`focus`) so the caller can mark and
// focus it.
function wizardFieldMoney(field,currency){
  var raw=wizardFieldText(field);
  if(!raw)throw Object.assign(new Error('Enter an amount'),{focus:field});
  return wizardAt(field,function(){return wizardMoneyToMinor(raw,currency)});
}
// A whole number within the field's own `min` and `max`, which the page
// renders from the server's limits; `most` is the maximum when the field's own
// does not decide it. A blank field is refused like any other.
function wizardWholeNumber(field,label,most){
  var raw=wizardFieldText(field),minimum=field.getAttribute('min'),maximum=most===undefined?field.getAttribute('max'):most;
  var value=Number(raw);
  if(raw===''||!Number.isSafeInteger(value)||(minimum!==null&&value<Number(minimum))||(maximum!==null&&value>Number(maximum)))
    wizardRefuse(label+' must be a whole number'+(minimum!==null&&maximum!==null?' from '+minimum+' to '+maximum:minimum!==null?' of at least '+minimum:'')+'.',field);
  return value;
}
// The same for a field whose placeholder says what leaving it blank means:
// `blank` then. A browser reports text it cannot read as blank too.
function wizardOptionalWholeNumber(field,label,blank){
  return wizardFieldText(field)===''&&!field.validity.badInput?blank:wizardWholeNumber(field,label);
}
function wizardMinorToDisplay(minor,currency){
  var exponent=wizardCurrencyExponent(currency),raw=String(minor).padStart(exponent+1,'0');
  return exponent===0?raw:raw.slice(0,-exponent)+'.'+raw.slice(-exponent);
}
function collectWizardVariables(){
  var variables=[],keys=new Set();
  document.querySelectorAll('[data-variable-row]').forEach(function(row,index){
    var key=wizardFieldText(row.querySelector('[data-variable-key]'));var label=wizardFieldText(row.querySelector('[data-variable-label]'));var kind=row.querySelector('[data-variable-kind]').value;
    if(!/^[A-Za-z0-9_]+$/.test(key))wizardRefuse('Each customer input needs a unique key using letters, numbers, and underscores.',row.querySelector('[data-variable-key]'));
    if(keys.has(key))wizardRefuse('Customer input keys must be unique: '+key,row.querySelector('[data-variable-key]'));keys.add(key);
    if(!label)wizardRefuse('Each customer input needs a label.',row.querySelector('[data-variable-label]'));
    var variable={key:key,kind:kind,label:label,required:row.querySelector('[data-variable-required]').checked,visibility:row.querySelector('[data-variable-visibility]').value,sort_order:index};
    var minimum=wizardFieldText(row.querySelector('[data-variable-min]')),maximum=wizardFieldText(row.querySelector('[data-variable-max]')),step=wizardFieldText(row.querySelector('[data-variable-step]'));
    if((kind==='integer'||kind==='number'||kind==='date'||kind==='date_time')&&minimum)variable.minimum=minimum;
    if((kind==='integer'||kind==='number'||kind==='date'||kind==='date_time')&&maximum)variable.maximum=maximum;
    if((kind==='integer'||kind==='number')&&step)variable.step=step;
    if(kind==='select'||kind==='multi_select'){
      variable.allowed_values=wizardFieldText(row.querySelector('[data-variable-options]')).split(',').map(function(v){return v.trim()}).filter(Boolean);
      if(variable.allowed_values.length===0)wizardRefuse('Choice input '+key+' needs at least one allowed value.',row.querySelector('[data-variable-options]'));
    }
    var help=wizardFieldText(row.querySelector('[data-variable-help]')),defaultRaw=wizardFieldText(row.querySelector('[data-variable-default]'));
    if(help)variable.help_text=help;
    if(kind==='text'){var maximumLength=wizardOptionalWholeNumber(row.querySelector('[data-variable-length]'),'Maximum text length',null);if(maximumLength!==null)variable.maximum_length=maximumLength}
    if(defaultRaw!==''){
      if(kind==='multi_select')variable.default_value=defaultRaw.split(',').map(function(value){return value.trim()}).filter(Boolean);
      else variable.default_value=wizardAt(row.querySelector('[data-variable-default]'),function(){return wizardConditionValue(defaultRaw,variable)});
    }
    variables.push(variable);
  });
  return variables;
}
function wizardConditionValue(raw,variable){
  if(!variable)return raw;
  if(variable.kind==='boolean'){
    if(raw!=='true'&&raw!=='false')throw new Error('Yes / no values must be true or false.');return raw==='true';
  }
  if(variable.kind==='integer'){
    if(!/^-?\d+$/.test(raw))throw new Error('Whole number values must have no decimals.');return Number(raw);
  }
  if(variable.kind==='number'){
    if(!/^-?(?:\d+(?:\.\d*)?|\.\d+)$/.test(raw))throw new Error('Number values must be plain decimal numbers.');return raw;
  }
  if(variable.kind==='date'&&!/^\d{4}-\d{2}-\d{2}$/.test(raw))throw new Error('Date values must use YYYY-MM-DD.');
  if(variable.kind==='date_time'&&!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(raw))throw new Error('Date and time values must use YYYY-MM-DDTHH:MM.');
  return raw;
}
function wizardPricingLines(raw){return String(raw).split(/\r?\n/).map(function(line){return line.trim()}).filter(Boolean)}
function wizardParseLookup(raw,currency,key){
  var prices={};wizardPricingLines(raw).forEach(function(line){
    var split=line.indexOf('=');if(split<1)throw new Error('Lookup row '+key+' must use choice = amount.');
    var choice=line.slice(0,split).trim(),value=line.slice(split+1).trim();
    if(!choice||Object.prototype.hasOwnProperty.call(prices,choice))throw new Error('Lookup choices on '+key+' must be non-empty and unique.');
    prices[choice]=wizardMoneyToMinor(value,currency);
  });
  if(Object.keys(prices).length===0)throw new Error('Lookup row '+key+' needs at least one choice and amount.');return prices;
}
function wizardParseTiers(raw,currency,key){
  var tiers=wizardPricingLines(raw).map(function(line,index,lines){
    var parts=line.split('|').map(function(part){return part.trim()});
    if(parts.length<2||parts.length>3)throw new Error('Tier row '+key+' must use upper bound | unit amount | optional flat amount.');
    var open=parts[0]==='*',upTo=open?undefined:Number(parts[0]);
    if(!open&&(!Number.isSafeInteger(upTo)||upTo<1))throw new Error('Tier bounds on '+key+' must be positive whole numbers.');
    if(open&&index!==lines.length-1)throw new Error('Only the final tier on '+key+' may use *.');
    if(!open&&index===lines.length-1)throw new Error('The final tier on '+key+' must use *.');
    var tier={unit_amount_minor:wizardMoneyToMinor(parts[1],currency),flat_amount_minor:wizardMoneyToMinor(parts[2]||'0',currency)};
    if(!open)tier.up_to=upTo;return tier;
  });
  if(tiers.length===0)throw new Error('Tiered row '+key+' needs at least one tier.');
  for(var i=1;i<tiers.length;i++){if(tiers[i-1].up_to!==undefined&&tiers[i].up_to!==undefined&&tiers[i].up_to<=tiers[i-1].up_to)throw new Error('Tier bounds on '+key+' must increase.')}
  return tiers;
}
function productWizardShippingChanged(){
  var settings=wizardById('wizard-shipping-settings'),shipping=wizardById('wizard-shipping-address');
  if(settings&&shipping)settings.hidden=!shipping.checked;
}
function wizardParseShippingCountries(raw){
  var seen=new Set(),countries=String(raw).split(',').map(function(value){return value.trim().toUpperCase()}).filter(Boolean);
  if(countries.length===0)throw new Error('Add at least one allowed shipping country.');
  countries.forEach(function(country){if(!/^[A-Z]{2}$/.test(country))throw new Error('Shipping countries must use two-letter codes.');if(seen.has(country))throw new Error('Shipping countries must be unique.');seen.add(country)});
  return countries;
}
function wizardParseShippingOptions(raw,currency,taxBehavior){
  var units=new Set(['hour','day','business_day','week','month']);
  var options=wizardPricingLines(raw).map(function(line){
    var parts=line.split('|').map(function(part){return part.trim()});
    if(parts.length<2||parts.length>6)throw new Error('Shipping options must use name | amount | minimum | maximum | unit | optional Stripe rate ID.');
    while(parts.length<6)parts.push('');
    var name=parts[0],minimum=parts[2]===''?undefined:Number(parts[2]),maximum=parts[3]===''?undefined:Number(parts[3]),unit=parts[4],stripeId=parts[5];
    if(!name)throw new Error('Each shipping option needs a name.');
    if(minimum!==undefined&&(!Number.isSafeInteger(minimum)||minimum<1))throw new Error('Shipping estimate minimums must be positive whole numbers.');
    if(maximum!==undefined&&(!Number.isSafeInteger(maximum)||maximum<1))throw new Error('Shipping estimate maximums must be positive whole numbers.');
    if(minimum!==undefined&&maximum!==undefined&&minimum>maximum)throw new Error('Shipping estimate minimums must not exceed maximums.');
    if((minimum!==undefined||maximum!==undefined)&&!units.has(unit))throw new Error('Shipping estimates need a valid time unit.');
    if(minimum===undefined&&maximum===undefined&&unit!=='')throw new Error('A shipping time unit needs a minimum or maximum estimate.');
    if(stripeId&&!/^shr_[A-Za-z0-9_]+$/.test(stripeId))throw new Error('Stripe shipping rate IDs must start with shr_.');
    var option={display_name:name,amount_minor:wizardMoneyToMinor(parts[1],currency),tax_behavior:taxBehavior,stripe_shipping_rate_id:stripeId};
    if(minimum!==undefined||maximum!==undefined){option.delivery_estimate={minimum:minimum,maximum:maximum,unit:unit}}
    return option;
  });
  return options;
}
function collectWizardComponents(variables,currency,subscription,interval,intervalCount){
  var components=[],keys=new Set(),byKey={};variables.forEach(function(v){byKey[v.key]=v});
  document.querySelectorAll('[data-component-row]').forEach(function(row,index){
    var key=wizardFieldText(row.querySelector('[data-component-key]')),label=wizardFieldText(row.querySelector('[data-component-label]'));
    if(!/^[A-Za-z][A-Za-z0-9_]*$/.test(key)||keys.has(key))wizardRefuse('Each price row needs a unique key using letters, numbers, and underscores.',row.querySelector('[data-component-key]'));keys.add(key);
    if(!label)wizardRefuse('Each price row needs a label.',row.querySelector('[data-component-label]'));
    var type=row.querySelector('[data-component-type]').value,inputField=row.querySelector('[data-component-input]'),input=wizardFieldText(inputField),details=row.querySelector('[data-component-details]'),amount;
    var numeric=type==='per_unit'||type==='flat_plus_per_unit'||type==='graduated'||type==='volume'||type==='package';
    if(type!=='fixed'&&!byKey[input])wizardRefuse('Price row '+key+' must reference an existing input.',inputField);
    if(numeric&&byKey[input].kind!=='integer'&&byKey[input].kind!=='number')wizardRefuse('Price row '+key+' must reference a number input.',inputField);
    if(type==='fixed')amount={type:'fixed',unit_amount_minor:wizardFieldMoney(row.querySelector('[data-component-amount]'),currency)};
    else if(type==='per_unit')amount={type:'per_unit',input:input,unit_amount_minor:wizardFieldMoney(row.querySelector('[data-component-amount]'),currency)};
    else if(type==='flat_plus_per_unit')amount={type:'flat_plus_per_unit',base_amount_minor:wizardFieldMoney(row.querySelector('[data-component-base]'),currency),input:input,unit_amount_minor:wizardFieldMoney(row.querySelector('[data-component-amount]'),currency)};
    else if(type==='lookup'){
      if(byKey[input].kind!=='select'&&byKey[input].kind!=='text')wizardRefuse('Lookup row '+key+' must reference a choice or text input.',inputField);
      amount={type:'lookup',input:input,prices:wizardAt(details,function(){return wizardParseLookup(wizardFieldText(details),currency,key)})};
    }else if(type==='graduated'||type==='volume')amount={type:type,input:input,tiers:wizardAt(details,function(){return wizardParseTiers(wizardFieldText(details),currency,key)})};
    else if(type==='package'){
      var packageSize=wizardWholeNumber(row.querySelector('[data-component-package-size]'),'Units per package');
      amount={type:'package',input:input,units_per_package:packageSize,package_amount_minor:wizardFieldMoney(row.querySelector('[data-component-amount]'),currency),rounding:row.querySelector('[data-component-rounding]').value};
    }else throw new Error('Price row '+key+' uses an unknown calculation.');
    var conditionType=row.querySelector('[data-component-condition]').value,conditionField=row.querySelector('[data-condition-input]'),conditionInput=wizardFieldText(conditionField),valueField=row.querySelector('[data-condition-value]'),rawCondition=wizardFieldText(valueField);var condition={op:'always'};
    if(conditionType==='advanced_preserved'){
      try{condition=JSON.parse(row.dataset.preservedCondition)}catch(_error){throw new Error('Advanced condition on '+key+' could not be preserved.')}
    }else if(conditionType!=='always'){
      if(!byKey[conditionInput])wizardRefuse('Condition on '+key+' must reference an existing input.',conditionField);
      if(conditionType==='present')condition={op:'present',input:conditionInput};
      else if(conditionType==='in'){
        var conditionValues=rawCondition.split(',').map(function(value){return value.trim()}).filter(Boolean);
        if(conditionValues.length===0)wizardRefuse('Condition on '+key+' needs at least one comparison value.',valueField);
        condition={op:'in',input:conditionInput,values:wizardAt(valueField,function(){return conditionValues.map(function(value){return wizardConditionValue(value,byKey[conditionInput])})})};
      }else{
        if(rawCondition==='')wizardRefuse('Condition on '+key+' needs a comparison value.',valueField);
        condition={op:conditionType,input:conditionInput,value:wizardAt(valueField,function(){return wizardConditionValue(rawCondition,byKey[conditionInput])})};
      }
    }
    var quantity={type:'fixed',value:1},metadata={};
    if(row.dataset.preservedQuantity){try{quantity=JSON.parse(row.dataset.preservedQuantity)}catch(_error){throw new Error('Advanced quantity rule on '+key+' could not be preserved.')}}
    if(row.dataset.preservedMetadata){try{metadata=JSON.parse(row.dataset.preservedMetadata)}catch(_error){throw new Error('Metadata on '+key+' could not be preserved.')}}
    var component={key:key,label:label,description:wizardFieldText(row.querySelector('[data-component-description]')),sort_order:index,required:row.querySelector('[data-component-required]').checked,amount:amount,quantity:quantity,condition:condition,metadata:metadata};
    if(subscription)component.recurrence={interval:interval,interval_count:intervalCount};
    components.push(component);
  });
  if(components.length===0)throw new Error('Add at least one itemized price row.');return components;
}
// What the pricing step decides: the offer, with the item-total limits as its
// only checkout options.
function productWizardPricing(){
  var subscription=productWizardIsSubscription(),configurable=productWizardIsConfigurable();
  var currency=wizardFieldText(wizardById('wizard-currency')).toUpperCase();
  if(!/^[A-Z]{3}$/.test(currency))wizardRefuse('Currency must be a three-letter ISO code.',wizardById('wizard-currency'));
  var unit=wizardById('wizard-interval'),interval=unit.value,intervalCount=subscription?wizardIntervalCount(unit):1;
  var variables=[],components=[];
  if(configurable){variables=collectWizardVariables();components=collectWizardComponents(variables,currency,subscription,interval,intervalCount)}
  else{
    var amount=wizardFieldMoney(wizardById('wizard-price'),currency);
    var component={key:'price',label:wizardFieldText(wizardById('wizard-name'))||'Price',sort_order:0,required:true,amount:{type:'fixed',unit_amount_minor:amount},quantity:{type:'fixed',value:1},condition:{op:'always'}};
    if(subscription)component.recurrence={interval:interval,interval_count:intervalCount};components=[component];
  }
  var tiered=components.some(function(component){return component.amount.type==='graduated'||component.amount.type==='volume'});
  var minimumField=wizardById('wizard-minimum-total'),maximumField=wizardById('wizard-maximum-total'),checkout={};
  if(wizardFieldText(minimumField))checkout.minimum_total_minor=wizardFieldMoney(minimumField,currency);
  if(wizardFieldText(maximumField))checkout.maximum_total_minor=wizardFieldMoney(maximumField,currency);
  return {name:wizardFieldText(wizardById('wizard-name'))||'New offer',mode:subscription?'subscription':'payment',currency:currency,pricing_model:configurable?'components':'fixed',recurring_interval:subscription?interval:null,interval_count:intervalCount,usage_type:'licensed',billing_scheme:tiered?'tiered':'per_unit',tax_behavior:wizardById('wizard-tax-behavior').value,variables:variables,components:components,checkout:checkout};
}
// The whole offer: the pricing step's, with the checkout step's options.
function buildProductWizardOffer(){
  var offer=productWizardPricing(),subscription=productWizardIsSubscription(),collectShipping=wizardById('wizard-shipping-address').checked;
  var countries=wizardById('wizard-shipping-countries'),options=wizardById('wizard-shipping-options');
  Object.assign(offer.checkout,{
    allow_promotion_codes:wizardById('wizard-promotions').checked,
    automatic_tax:wizardById('wizard-automatic-tax').checked,
    collect_billing_address:wizardById('wizard-billing-address').checked,
    collect_shipping_address:collectShipping,
    allowed_shipping_countries:collectShipping?wizardAt(countries,function(){return wizardParseShippingCountries(wizardFieldText(countries))}):[],
    shipping_options:collectShipping?wizardAt(options,function(){return wizardParseShippingOptions(wizardFieldText(options),offer.currency,offer.tax_behavior)}):[],
    create_customer:!subscription&&wizardById('wizard-create-customer').checked,
    require_terms_consent:wizardById('wizard-terms').checked,
    trial_days:subscription?wizardOptionalWholeNumber(wizardById('wizard-trial-days'),'Free trial days',0):0
  });
  return offer;
}
// The web address the fields give: typed, or made from the name.
function productWizardAddress(){return wizardFieldText(wizardById('wizard-slug'))||productWizardSlug(wizardFieldText(wizardById('wizard-name')))}
function productWizardProduct(){
  var nameField=wizardById('wizard-name'),slugField=wizardById('wizard-slug'),imageField=wizardById('wizard-image'),name=wizardFieldText(nameField),slug=productWizardAddress();
  if(!name)wizardRefuse('Product name is required.',nameField);
  if(wizardFieldText(slugField)&&!slugField.checkValidity())wizardRefuse('Web address may contain only lowercase letters, numbers, and single hyphens between them.',slugField);
  if(!slug)wizardRefuse('Product name must contain at least one letter or number.',nameField);
  if(wizardFieldText(imageField)&&!imageField.checkValidity())wizardRefuse('Image URL must be a valid absolute URL.',imageField);
  var tags=wizardFieldText(wizardById('wizard-tags')).split(',').map(function(v){return v.trim()}).filter(Boolean);
  return {name:name,slug:slug,description:wizardFieldText(wizardById('wizard-description')),image_url:wizardFieldText(imageField),tags:tags,currency:wizardFieldText(wizardById('wizard-currency')).toUpperCase(),fulfillment_kind:wizardById('wizard-fulfillment').value,product_template_id:productWizardTemplate(),metadata:{impresspress_template:productWizardTemplate()}};
}
function renderProductWizardReview(){
  var target=wizardById('wizard-review'),review=productWizardReview;target.replaceChildren();
  if(!review)return;
  var line=function(tag,text,className){var el=document.createElement(tag);if(className)el.className=className;el.textContent=text;return el};
  var rows=document.createElement('ul');rows.className='product-wizard-review__rows';review.price_rows.forEach(function(row){rows.appendChild(line('li',row))});
  target.append(line('h4',wizardFieldText(wizardById('wizard-name'))),line('p',review.terms,'text-muted text-sm'),rows,line('p',review.checkout,'text-muted text-sm'));
}
async function productWizardRequest(path,method,body){
  var response;
  try{response=await fetch(path,{method:method,credentials:'same-origin',headers:{'Content-Type':'application/json'},body:body===undefined?undefined:JSON.stringify(body)})}
  catch(_){throw new Error('The server did not answer. Check your connection and try again.')}
  var data={};try{data=await response.json()}catch(_){}
  if(!response.ok)throw Object.assign(new Error(data.message||data.error||'The server rejected the product configuration.'),{status:response.status});return data;
}
// Whether `stored`, an offer the server answered with, is what `wanted` asks
// for. The server adds its own ids and spells out as an empty value what a
// request leaves out.
function wizardOfferIs(wanted,stored){
  var own=['id','product_id','version','stripe_product_id','stripe_price_id'];
  var plain=function(value,drop){
    if(Array.isArray(value))return value.map(function(item){return plain(item,[])});
    if(value===null||typeof value!=='object')return value;
    var kept={};
    Object.keys(value).sort().forEach(function(key){
      var member=plain(value[key],[]);
      if(drop.indexOf(key)===-1&&member!==undefined&&member!==null&&member!==''&&(typeof member!=='object'||Object.keys(member).length>0))kept[key]=member;
    });
    return kept;
  };
  var text=function(offer){return JSON.stringify([plain(Object.assign({},offer,{components:undefined}),own),offer.components.map(function(component){return plain(component,own)})])};
  return text(wanted)===text(stored);
}
// The offers of the product that nobody has archived, as the server has them
// now: all as `listed`, and those this wizard wrote as `written`. It wrote the
// ones whose create it has an answer to, and one known by its pricing when a
// create it sent went unanswered. Any other was added on the product's page.
async function productWizardOffers(offers){
  var draft=productWizardDraft,listed=(await productWizardRequest(offers,'GET')).offers.filter(function(managed){return managed.status!=='archived'});
  if(draft.unansweredOffer){
    var arrived=listed.find(function(managed){return draft.offerIds.indexOf(managed.offer.id)===-1&&wizardOfferIs(draft.unansweredOffer,managed.offer)});
    if(arrived){draft.offerIds.push(arrived.offer.id);draft.unansweredOffer=null}
  }
  return {listed:listed,written:listed.filter(function(managed){return draft.offerIds.indexOf(managed.offer.id)!==-1})};
}
async function productWizardCreateOffer(offers,offer){
  productWizardDraft.unansweredOffer=offer;
  var managed;
  try{managed=await productWizardRequest(offers,'POST',offer)}
  catch(error){if(error.status&&error.status<500)productWizardDraft.unansweredOffer=null;throw error}
  if(!managed.offer||!managed.offer.id)throw new Error('Pricing creation returned no offer ID.');
  productWizardDraft.offerIds.push(managed.offer.id);productWizardDraft.unansweredOffer=null;return managed;
}
// Leave the product with `offer` as the wizard's one offer, published for
// "publish", whatever an earlier attempt left there. A published offer cannot
// be edited and the server has no request that replaces one, but it lets
// several be active. So the replacement is finished first and the offer it
// replaces is archived last: a product on sale always has one to buy, and a
// retry finds whichever of these steps are left.
async function productWizardSaveOffer(offers,offer,resumed,intent){
  var url=function(managed){return offers+'/'+encodeURIComponent(managed.offer.id)};
  var statusOf=function(managed){return async function(){
    var now=(await productWizardRequest(offers,'GET')).offers.find(function(listed){return listed.offer.id===managed.offer.id});
    return now&&now.status;
  }};
  var written=resumed?(await productWizardOffers(offers)).written:[];
  var current=written.find(function(managed){return managed.status==='active'&&wizardOfferIs(offer,managed.offer)});
  if(!current){
    var draft=written.find(function(managed){return managed.status==='draft'});
    current=draft?await productWizardRequest(url(draft),'PATCH',offer):await productWizardCreateOffer(offers,offer);
    if(!current.offer||!current.offer.id)throw new Error('Pricing update returned no offer ID.');
    if(intent==='publish')await productWizardConfirm(function(){return productWizardRequest(url(current)+'/publish','POST',{})},statusOf(current),['active']);
  }
  for(var managed of written){
    if(managed.offer.id===current.offer.id)continue;
    await productWizardConfirm(function(){return productWizardRequest(url(managed),'DELETE')},statusOf(managed),['archived']);
  }
}
// What the server says the product's status is.
async function productWizardStatus(productUrl){
  var status=(await productWizardRequest(productUrl,'GET')).status;
  if(!status)throw new Error('The server did not say whether the product is published. Try again.');
  return status;
}
// Make a change and return the status the server confirms. When its answer is
// lost or cut off the change may have been made all the same, so `ask` finds
// out before anything is said about it; `wanted` are the statuses that mean it
// was.
async function productWizardConfirm(change,ask,wanted){
  var failure=new Error('The server did not confirm the change. Try again.'),status;
  try{status=(await change()).status}
  catch(error){if(error.status&&error.status<500)throw error;failure=error}
  if(!status)status=await ask();
  if(wanted.indexOf(status)===-1)throw failure;
  return status;
}
// Write the product, its offer and, for "publish", their publication.
// Returns the address of the page to end on, which carries the status the
// server gave: an earlier attempt may have got further than its answers did.
async function productWizardSave(intent){
  var config=window.__productWizardConfig,product=productWizardProduct(),offer=buildProductWizardOffer(),resumed=productWizardDraft.productId!=='',status;
  if(resumed)status=(await productWizardRequest(config.product_collection+'/'+encodeURIComponent(productWizardDraft.productId),'PATCH',product)).status;
  else{
    var created;
    try{
      created=await productWizardRequest(config.product_collection,'POST',product);
      if(!created.id)throw new Error('Product creation returned no product ID.');
    }catch(error){if(!error.status||error.status>=500)productWizardDraft.unansweredSlug=product.slug;throw error}
    productWizardDraft.productId=created.id;productWizardDraft.unansweredSlug='';status=created.status;
  }
  var id=encodeURIComponent(productWizardDraft.productId),productUrl=config.product_collection+'/'+id,offers=productUrl+'/offers',page=config.detail_base_url+id;
  if(!status)status=await productWizardStatus(productUrl);
  if(intent==='draft'&&status!=='draft'){
    // The product page has no way back to a draft, so neither has this: its
    // status and its offer stay as they are.
    var now=await productWizardOffers(offers),active=function(managed){return managed.status==='active'},entered=function(managed){return wizardOfferIs(offer,managed.offer)};
    var earlier=now.written.filter(active).some(function(managed){return !entered(managed)});
    if(!now.listed.filter(active).some(entered))throw new Error(productWizardStanding(status)+' Its pricing is not the pricing entered here. Use \u201cCreate and publish\u201d to '+(earlier?'replace it':'add the pricing entered here')+', or change prices on the product\u2019s page.');
    if(earlier)throw new Error(productWizardStanding(status)+' Its earlier pricing is still active beside the pricing entered here. Use \u201cCreate and publish\u201d to finish replacing it.');
    return page+'?already='+encodeURIComponent(status);
  }
  await productWizardSaveOffer(offers,offer,resumed,intent);
  if(intent==='publish'){
    var published=['active','pending_review'];
    if(published.indexOf(status)===-1)status=await productWizardConfirm(function(){return productWizardRequest(productUrl,'PATCH',{status:'active'})},function(){return productWizardStatus(productUrl)},published);
  }
  return page+'?created='+encodeURIComponent(status);
}
async function submitProductWizard(intent){
  if(productWizardBusy)return;
  productWizardSetBusy(true);
  var destination='';
  try{
    // Everything is checked again before anything is written, so a value the
    // server refuses never leaves a draft behind.
    if(await productWizardCheckStep(5)){
      try{destination=await productWizardSave(intent)}
      catch(error){
        if(error.status!==404)throw error;
        // Something was deleted under the save. The check finds out whether
        // it was the draft; the save then runs once more on what is left.
        if(await productWizardCheckStep(5))destination=await productWizardSave(intent);
      }
    }
  }catch(error){
    productWizardShowDraft();
    productWizardShowError(error.message||'Product setup failed.',error.focus);
  }
  if(!destination){productWizardSetBusy(false);return}
  // Saved: the page stays busy until the browser has left it.
  productWizardDirty=false;productWizardFinished=true;
  window.location.assign(destination);
}
// Once a save has got as far as a product, the page links to it until the
// wizard is finished.
function productWizardShowDraft(){
  var notice=wizardById('product-wizard-draft'),id=productWizardDraft.productId;
  notice.hidden=!id;
  if(id)wizardById('product-wizard-draft-gone').hidden=true;
  if(id)notice.querySelector('a').href=window.__productWizardConfig.detail_base_url+encodeURIComponent(id);
}
// Where a product stands when "Save draft" finds it is no draft any more.
function productWizardStanding(status){
  return {active:'This product is already published.',pending_review:'This product is already submitted for review.',archived:'This product is archived.'}[status]||'This product is no longer a draft.';
}
// The product page the wizard ends on says what happened, once: `created` is
// the status the save gave the product, `already` the one it found and left.
// Both are dropped from the address so a reload stays quiet. The toast
// listener is in chrome.js, a deferred script.
function productWizardAnnounceCreated(){
  var url=new URL(window.location.href),already=url.searchParams.get('already'),message=already?productWizardStanding(already):{draft:'Product saved as a draft.',active:'Product created and published.',pending_review:'Product created and submitted for review.'}[url.searchParams.get('created')];
  if(!message)return;
  url.searchParams.delete('created');url.searchParams.delete('already');window.history.replaceState(window.history.state,'',url);
  document.body.dispatchEvent(new CustomEvent('showToast',{detail:{message:message,type:already?'info':'success'}}));
}
// Bring what the page derives from its fields in line with the values they
// hold: which fields show, and the limit a count takes. A browser may put back
// earlier values without a change event, and only after this script has run.
// This runs whenever the page is shown again, so it never writes to a field
// or a list.
function productWizardDeriveFromFields(){
  document.querySelectorAll('select[data-count-field]').forEach(wizardIntervalChanged);
  if(window.__productWizardConfig){productWizardShowTemplateFields();productWizardShippingChanged()}
}
function initProductWizard(){productWizardTemplatePicked();productWizardDisplayStep(1)}
// The wizard's controls, delegated. They used to be `onclick`/`onchange`
// attributes; see the rule in ui/assets/chrome.js. The verbs are `pw-`
// prefixed because `data-action` is one namespace shared by every script on
// the page -- the product manager loads this file too, for the visual editor's
// "Add input" and "Add row" buttons and their rows' controls, which is why
// those verbs work on both pages from this one listener.
//
// Guarded for the reason spelled out at the top of products-seller-admin.js: an htmx swap
// re-executes this script against the same `document`, so an unguarded
// registration would accumulate one listener per swap.
(function(){
  if(window.__productWizardDelegated)return;
  window.__productWizardDelegated=true;
  document.addEventListener('submit',function(e){
    if(e.target&&e.target.id==='product-wizard-form'){e.preventDefault();productWizardNext()}
  });
  document.addEventListener('click',function(e){
    if(!(e.target instanceof Element))return;
    var el=e.target.closest('[data-action]');
    if(!el)return;
    var action=el.getAttribute('data-action');
    if(action==='pw-add-variable')addWizardVariable();
    else if(action==='pw-continue-draft')productWizardContinueDraft(el.dataset.draftId);
    else if(action==='pw-add-component')addWizardComponent();
    else if(action==='pw-remove-row'){productWizardDirty=true;el.closest('.offer-row').remove()}
    else if(action==='pw-previous')productWizardPrevious();
    else if(action==='pw-submit')submitProductWizard(el.getAttribute('data-wizard-intent'));
  });
  // Back to a wizard that finished, restored as it was left: start afresh.
  window.addEventListener('pageshow',function(e){
    if(e.persisted&&window.__productWizardConfig&&productWizardFinished)window.location.reload();
    else productWizardDeriveFromFields();
  });
  document.addEventListener('input',function(e){
    if(e.target instanceof Element&&e.target.closest('#product-wizard-form'))productWizardEdited(e.target);
  });
  window.addEventListener('beforeunload',function(e){
    if(window.__productWizardConfig&&productWizardDirty)e.preventDefault();
  });
  document.addEventListener('change',function(e){
    var el=e.target;
    if(!(el instanceof Element))return;
    var action=el.getAttribute('data-action');
    if(action==='pw-template-changed')productWizardTemplatePicked();
    else if(action==='pw-variable-kind-changed')wizardVariableKindChanged(el.closest('.offer-row'));
    else if(action==='pw-interval-changed')wizardIntervalChanged(el);
    else if(action==='pw-shipping-changed')productWizardShippingChanged();
  });
})();
// This file is loaded by two pages. The wizard page bootstraps
// `window.__productWizardConfig` and wants the wizard initialised; the product
// manager, where the wizard ends, announces what it created and otherwise
// loads the file only for the helper functions its visual offer editor reuses (`addWizardVariable`, `addWizardComponent`,
// `collectWizardComponents`, `wizardMinorToDisplay`) and has no wizard DOM to
// initialise. The init call used to sit in the page's inline `<script>` after
// the source; now that the source is an external file it has to live here,
// because htmx inserts a swapped-in `<script src>` with `async=false` (so it
// executes in order against other external scripts) while a following INLINE
// script executes immediately on insertion -- a trailing inline
// `initProductWizard()` would therefore run before this file had loaded.
// Latent, and not reachable today: nothing ever clears
// `window.__productWizardConfig`, so if the products links ever became
// htmx-boosted, loading the wizard and then swapping to the manager would
// leave a stale truthy global and init the wizard against the manager's DOM.
// Today both pages are reached by plain links, so each gets a fresh document.
productWizardDeriveFromFields();
if(window.__productWizardConfig)initProductWizard();
else if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',productWizardAnnounceCreated);
else productWizardAnnounceCreated();
