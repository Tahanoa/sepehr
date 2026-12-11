/**
 * POLARIS FORMS: CONTACT, LOGIN, REGISTER & FORGOT PASSWORD
 */

import { createElement } from '../../utils/dom';
import { createDemoSwitcherModal } from '../../components/dashboard/demo-switcher-modal';
import { authService } from '../../services/auth-service';
import { apiClient, ApiError } from '../../services/api-client';

export function createContactPage(): HTMLElement {
  const container = createElement('div', { className: 'max-w-4xl mx-auto px-4 sm:px-6 lg:px-8 py-12 space-y-8' });

  const header = createElement('div', { className: 'text-center space-y-3' });
  header.innerHTML = `
    <h1 class="text-3xl font-semibold text-brand-evergreen">تماس با کارشناسان سپهر</h1>
    <p class="text-gray-600 text-sm">جهت دریافت راهنمایی، پاسخ به پرسش‌ها یا هماهنگی جلسه دمو با ما در ارتباط باشید.</p>
  `;
  container.appendChild(header);

  const formCard = createElement('div', { className: 'bg-white p-8 rounded-3xl border border-gray-200 shadow-sm space-y-6' });

  const feedbackArea = createElement('div', { className: 'hidden p-4 rounded-xl text-xs font-bold' });
  formCard.appendChild(feedbackArea);

  const form = createElement('form', { className: 'space-y-4' });
  form.innerHTML = `
    <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">نام و نام خانوادگی <span class="text-red-500">*</span></label>
        <input type="text" name="name" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="مثال: علی محمدی">
      </div>
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">نام موسسه / مدرسه <span class="text-red-500">*</span></label>
        <input type="text" name="orgName" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="مثال: دبستان خرد">
      </div>
    </div>
    <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">ایمیل ارتباطی <span class="text-red-500">*</span></label>
        <input type="email" name="email" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="info@example.com">
      </div>
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">شماره تماس <span class="text-red-500">*</span></label>
        <input type="tel" name="phone" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="۰۹۱۲۰۰۰۰۰۰۰">
      </div>
    </div>
    <div class="space-y-1 text-right">
      <label class="block text-xs font-bold text-gray-700">موضوع پیام <span class="text-red-500">*</span></label>
      <select name="subject" class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber">
        <option value="general">مشاوره عمومی و دمو</option>
        <option value="sales">استعلام قیمت و خرید</option>
        <option value="support">پشتیبانی فنی</option>
      </select>
    </div>
    <div class="space-y-1 text-right">
      <label class="block text-xs font-bold text-gray-700">متن پیام <span class="text-red-500">*</span></label>
      <textarea name="message" rows="4" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="پیام خود را بنویسید..."></textarea>
    </div>
    <button type="submit" class="w-full py-3.5 rounded-xl bg-brand-evergreen hover:bg-brand-darkgreen text-white font-bold text-sm shadow transition-colors flex justify-center items-center gap-2">
      <span class="btn-text">ارسال پیام</span>
    </button>
  `;

  form.addEventListener('submit', (e) => {
    e.preventDefault();
    const btnText = form.querySelector('.btn-text');
    if (btnText) btnText.textContent = 'در حال ارسال پیام (دمو)...';

    setTimeout(() => {
      feedbackArea.className = 'p-4 rounded-xl text-xs font-bold bg-amber-50 border border-amber-200 text-amber-900 block';
      feedbackArea.textContent = 'فرم بررسی شد؛ سرویس تماس متصل نیست و پیامی ارسال یا ذخیره نشد.';
      if (btnText) btnText.textContent = 'ارسال پیام';
      form.reset();
    }, 600);
  });

  formCard.appendChild(form);
  container.appendChild(formCard);
  return container;
}

export function createLoginPage(): HTMLElement {
  const container = createElement('div', { className: 'max-w-md mx-auto px-4 py-12 space-y-6' });

  // Demo Switcher Banner Card
  const demoCard = createElement('div', {
    className: 'bg-gradient-to-br from-[rgb(var(--theme-primary))] to-[rgb(var(--theme-hover))] text-white p-6 rounded-3xl shadow-lg border border-[rgb(var(--theme-accent))]/30 space-y-3 dir-rtl text-right',
  });
  demoCard.innerHTML = `
    <div class="flex items-center justify-between">
      <span class="px-2.5 py-1 bg-[rgb(var(--theme-accent))] text-[rgb(var(--theme-primary))] text-[10px] font-bold rounded-lg">ورود سریع آزمایشی</span>
      <span class="text-xs text-amber-200">۱۴ نقش آزمایشی فعال</span>
    </div>
    <h2 class="text-base font-semibold text-white">ورود مستقیم به دمو سامانه</h2>
    <p class="text-xs text-gray-300 leading-relaxed">
      بدون نیاز به رمز عبور، نقش آزمایشی مورد نظر خود (مدیر، دبیر، دانش‌آموز، والدین، مشاور یا متقاضی) را در هر ۳ طرح انتخاب و بررسی کنید.
    </p>
  `;
  const enterDemoBtn = createElement('button', {
    className: 'w-full py-3 bg-[rgb(var(--theme-accent))] hover:bg-amber-600 text-[rgb(var(--theme-primary))] font-semibold text-xs rounded-xl shadow transition-colors flex items-center justify-center gap-2 focus:outline-none focus:ring-2 focus:ring-amber-300',
    textContent: 'مشاهده و انتخاب نقش‌های دمو',
  });
  enterDemoBtn.addEventListener('click', () => {
    const modal = createDemoSwitcherModal(() => {
      if (document.body.contains(modal)) document.body.removeChild(modal);
    });
    document.body.appendChild(modal);
  });
  demoCard.appendChild(enterDemoBtn);

  const card = createElement('div', { className: 'bg-white p-8 rounded-3xl border border-gray-200 shadow-lg space-y-6' });
  card.innerHTML = `
    <div class="text-center space-y-2">
      <div class="w-12 h-12 rounded-2xl bg-brand-evergreen text-white flex items-center justify-center mx-auto text-xl font-bold shadow-md">
        <svg class="w-7 h-7 stroke-current fill-none stroke-2" viewBox="0 0 24 24"><path d="M12 2L15 9L22 12L15 15L12 22L9 15L2 12L9 9L12 2Z"/></svg>
      </div>
      <h1 class="text-2xl font-semibold text-brand-evergreen">ورود با حساب کاربری</h1>
      <p class="text-xs text-gray-500">حساب کاربری مدرسه یا آموزشگاه خود را وارد نمایید</p>
    </div>
  `;

  const feedbackArea = createElement('div', { className: 'hidden p-3 rounded-xl text-xs font-bold' });
  card.appendChild(feedbackArea);

  const form = createElement('form', { className: 'space-y-4' });
  form.innerHTML = `
    <div class="space-y-1 text-right">
      <label class="block text-xs font-bold text-gray-700">پست الکترونیک یا نام کاربری</label>
      <input type="text" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="user@example.com">
    </div>
    <div class="space-y-1 text-right">
      <div class="flex justify-between items-center">
        <label class="block text-xs font-bold text-gray-700">کلمه عبور</label>
        <a href="/forgot-password" class="polaris-forgot-link text-xs text-brand-amber hover:underline">فراموشی کلمه عبور؟</a>
      </div>
      <div class="relative">
        <input type="password" id="login-pass" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="••••••••">
        <button type="button" id="toggle-pass" class="absolute left-3 top-2.5 text-xs text-gray-400 hover:text-gray-600">نمایش</button>
      </div>
    </div>
    <div class="flex items-center gap-2">
      <input type="checkbox" id="remember" class="rounded border-gray-300 text-brand-amber focus:ring-brand-amber">
      <label for="remember" class="text-xs text-gray-600">مرا به خاطر بسپار</label>
    </div>
    <button type="submit" class="w-full py-3 rounded-xl bg-brand-evergreen hover:bg-brand-darkgreen text-white font-bold text-sm shadow transition-colors">
      ورود به سامانه
    </button>
  `;

  const passInput = form.querySelector('#login-pass') as HTMLInputElement;
  const toggleBtn = form.querySelector('#toggle-pass') as HTMLButtonElement;
  if (toggleBtn && passInput) {
    toggleBtn.addEventListener('click', () => {
      const isPass = passInput.type === 'password';
      passInput.type = isPass ? 'text' : 'password';
      toggleBtn.textContent = isPass ? 'مخفی' : 'نمایش';
    });
  }

  const forgotLink = form.querySelector('.polaris-forgot-link');
  if (forgotLink) {
    forgotLink.addEventListener('click', (e) => {
      e.preventDefault();
      window.dispatchEvent(new CustomEvent('polaris-navigate', { detail: '/forgot-password' }));
    });
  }

  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const userInput = form.querySelector('input[type="text"]') as HTMLInputElement;
    const passInput = form.querySelector('#login-pass') as HTMLInputElement;
    const submitBtn = form.querySelector('button[type="submit"]') as HTMLButtonElement;

    const usernameOrEmail = userInput?.value.trim() || '';
    const password = passInput?.value || '';

    if (!usernameOrEmail || !password) {
      feedbackArea.className = 'p-3 rounded-xl text-xs font-bold bg-red-50 border border-red-200 text-red-900 block text-center';
      feedbackArea.textContent = 'لطفاً نام کاربری و کلمه عبور را وارد نمایید.';
      return;
    }

    submitBtn.disabled = true;
    const originalText = submitBtn.textContent;
    submitBtn.textContent = 'در حال اعتبارسنجی با سرور...';

    try {
      const session = await authService.signIn({ email: usernameOrEmail, password });
      feedbackArea.className = 'p-3 rounded-xl text-xs font-bold bg-emerald-50 border border-emerald-200 text-emerald-900 block text-center';
      feedbackArea.textContent = `ورود با موفقیت انجام شد. خوش آمدید ${session.user.name}`;

      setTimeout(() => {
        const orgId = session.user.memberships[0]?.organizationId || 'org-101';
        window.dispatchEvent(new CustomEvent('polaris-navigate', { detail: `/app/${orgId}/overview` }));
      }, 500);
    } catch (err) {
      feedbackArea.className = 'p-3 rounded-xl text-xs font-bold bg-red-50 border border-red-200 text-red-900 block text-center';
      const baseMsg = (err as Error).message || 'خطایی در ورود رخ داد.';
      const reqId = err instanceof ApiError && err.requestId ? ` (کد پیگیری: ${err.requestId.slice(0, 8)})` : '';
      feedbackArea.textContent = `${baseMsg}${reqId}`;
    } finally {
      submitBtn.disabled = false;
      submitBtn.textContent = originalText;
    }
  });

  card.appendChild(form);
  container.appendChild(demoCard);
  container.appendChild(card);
  return container;
}

export function createRegisterPage(preselectedPlanId?: string): HTMLElement {
  const container = createElement('div', { className: 'max-w-2xl mx-auto px-4 py-12 space-y-8' });

  const card = createElement('div', { className: 'bg-white p-8 rounded-3xl border border-gray-200 shadow-md space-y-6' });
  card.innerHTML = `
    <div class="text-center space-y-2">
      <h1 class="text-2xl font-semibold text-brand-evergreen">درخواست راه اندازی و مشاوره موسسه</h1>
      <p class="text-xs text-gray-600">پس از تکمیل فرم، کارشناسان سپهر جهت ارائه مشاوره تخصصی با شما تماس خواهند گرفت.</p>
    </div>
  `;

  const feedbackArea = createElement('div', { className: 'hidden p-4 rounded-xl text-xs font-bold' });
  card.appendChild(feedbackArea);

  const form = createElement('form', { className: 'space-y-4' });
  form.innerHTML = `
    <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">نام موسسه / مدرسه <span class="text-red-500">*</span></label>
        <input type="text" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber">
      </div>
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">طرح مورد نظر <span class="text-red-500">*</span></label>
        <select name="plan" class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber">
          <option value="elementary" ${preselectedPlanId === 'elementary' ? 'selected' : ''}>طرح مدارس ابتدایی (۱-۶)</option>
          <option value="secondary" ${preselectedPlanId === 'secondary' ? 'selected' : ''}>طرح مدارس متوسطه (۷-۱۲)</option>
          <option value="institute" ${preselectedPlanId === 'institute' ? 'selected' : ''}>طرح آموزشگاه‌های آزاد و زبان</option>
        </select>
      </div>
    </div>
    <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">نام رابط / مسئول <span class="text-red-500">*</span></label>
        <input type="text" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber">
      </div>
      <div class="space-y-1 text-right">
        <label class="block text-xs font-bold text-gray-700">شماره تلفن همراه <span class="text-red-500">*</span></label>
        <input type="tel" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="۰۹۱۲۰۰۰۰۰۰۰">
      </div>
    </div>
    <div class="space-y-1 text-right">
      <label class="block text-xs font-bold text-gray-700">توضیحات تکمیلی (اختیاری)</label>
      <textarea rows="3" class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber"></textarea>
    </div>
    <div class="flex items-center gap-2">
      <input type="checkbox" required id="terms-check" class="rounded border-gray-300 text-brand-amber focus:ring-brand-amber">
      <label for="terms-check" class="text-xs text-gray-600">با <a href="/terms" class="polaris-terms-link text-brand-amber underline">قوانین و حریم خصوصی</a> موافقم.</label>
    </div>
    <button type="submit" class="w-full py-3.5 rounded-xl bg-brand-amber hover:brightness-95 text-gray-900 font-bold text-sm shadow transition-colors">
      ثبت درخواست مشاوره
    </button>
  `;

  const termsLink = form.querySelector('.polaris-terms-link');
  if (termsLink) {
    termsLink.addEventListener('click', (e) => {
      e.preventDefault();
      window.dispatchEvent(new CustomEvent('polaris-navigate', { detail: '/terms' }));
    });
  }

  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const inputs = form.querySelectorAll<HTMLInputElement>('input[type="text"]');
    const orgName = inputs[0]?.value.trim() || '';
    const submitBtn = form.querySelector<HTMLButtonElement>('button[type="submit"]');

    if (!orgName) {
      feedbackArea.className = 'p-4 rounded-xl text-xs font-bold bg-red-50 border border-red-200 text-red-900 block text-center';
      feedbackArea.textContent = 'لطفاً نام موسسه یا مدرسه را وارد نمایید.';
      return;
    }

    if (submitBtn) submitBtn.disabled = true;
    try {
      const created = await apiClient.createOrganization(orgName);
      feedbackArea.className = 'p-4 rounded-xl text-xs font-bold bg-emerald-50 border border-emerald-200 text-emerald-900 block text-center';
      feedbackArea.textContent = `سازمان «${created.name}» با شناسه ${created.id.slice(0, 8)} در پایگاه داده ثبت شد.`;
      await authService.restoreBackendSession();
    } catch (err) {
      const apiErr = err instanceof ApiError ? err : null;
      feedbackArea.className = 'p-4 rounded-xl text-xs font-bold bg-red-50 border border-red-200 text-red-900 block text-center';
      if (apiErr && apiErr.status === 401) {
        feedbackArea.textContent = 'ثبت سازمان در پایگاه داده نیازمند ورود قبلی با حساب کاربری معتبر است. لطفاً ابتدا از صفحه ورود وارد شوید.';
      } else {
        feedbackArea.textContent = (err as Error).message || 'خطا در ارتباط با سرویس ثبت سازمان.';
      }
    } finally {
      if (submitBtn) submitBtn.disabled = false;
    }
  });

  card.appendChild(form);
  container.appendChild(card);
  return container;
}

export function createForgotPasswordPage(): HTMLElement {
  const container = createElement('div', { className: 'max-w-md mx-auto px-4 py-16 space-y-8' });

  const card = createElement('div', { className: 'bg-white p-8 rounded-3xl border border-gray-200 shadow-md space-y-6' });
  card.innerHTML = `
    <div class="text-center space-y-2">
      <h1 class="text-2xl font-semibold text-brand-evergreen">بازیابی کلمه عبور</h1>
      <p class="text-xs text-gray-500">ایمیل ثبت‌شده در سامانه را وارد نمایید</p>
    </div>
  `;

  const feedbackArea = createElement('div', { className: 'hidden p-3 rounded-xl text-xs font-bold' });
  card.appendChild(feedbackArea);

  const form = createElement('form', { className: 'space-y-4' });
  form.innerHTML = `
    <div class="space-y-1 text-right">
      <label class="block text-xs font-bold text-gray-700">پست الکترونیک ثبت شده</label>
      <input type="email" required class="w-full px-4 py-2.5 rounded-xl border border-gray-300 text-sm focus:border-brand-amber focus:ring-1 focus:ring-brand-amber" placeholder="user@example.com">
    </div>
    <button type="submit" class="w-full py-3 rounded-xl bg-brand-evergreen hover:bg-brand-darkgreen text-white font-bold text-sm shadow transition-colors">
      ارسال لینک بازیابی
    </button>
    <div class="text-center pt-2">
      <a href="/login" class="polaris-back-login text-xs text-gray-500 hover:text-brand-evergreen">بازگشت به صفحه ورود</a>
    </div>
  `;

  const backLogin = form.querySelector('.polaris-back-login');
  if (backLogin) {
    backLogin.addEventListener('click', (e) => {
      e.preventDefault();
      window.dispatchEvent(new CustomEvent('polaris-navigate', { detail: '/login' }));
    });
  }

  form.addEventListener('submit', (e) => {
    e.preventDefault();
    feedbackArea.className = 'p-3 rounded-xl text-xs font-bold bg-gray-100 border border-gray-300 text-gray-800 block text-center';
    feedbackArea.textContent = 'سرویس بازیابی رمز متصل نیست؛ ایمیلی ارسال نشد. برای بررسی سامانه از ورود دمو استفاده کنید.';
  });

  card.appendChild(form);
  container.appendChild(card);
  return container;
}

