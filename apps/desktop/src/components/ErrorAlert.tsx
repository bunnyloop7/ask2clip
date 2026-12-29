import {
  errorGuidance,
  isFixedInToolDoctor,
  type Locale,
  type MessageCatalog,
} from '@ask2clip/core';

export interface ErrorAlertProps {
  code: string;
  locale: Locale;
  isYtDlpOld: boolean;
  t: MessageCatalog;
  onOpenDoctor: () => void;
  onOpenGetStarted: () => void;
}

export function ErrorAlert({
  code,
  locale,
  isYtDlpOld,
  t,
  onOpenDoctor,
  onOpenGetStarted,
}: ErrorAlertProps) {
  const guidance = errorGuidance(code, locale);
  const isToolProblem = isFixedInToolDoctor(code);
  return (
    <section className="alert" role="alert">
      <strong>{guidance.cause}</strong>
      <span>{guidance.nextAction}</span>
      {isToolProblem && isYtDlpOld && <span>{t.ytDlpOutdated}</span>}
      {isToolProblem && (
        <button type="button" className="btn-sm alert-action" onClick={onOpenDoctor}>
          {t.openToolDoctor}
        </button>
      )}
      {code === 'ONBOARDING_REQUIRED' && (
        <button type="button" className="btn-sm alert-action" onClick={onOpenGetStarted}>
          {t.openGetStarted}
        </button>
      )}
    </section>
  );
}
