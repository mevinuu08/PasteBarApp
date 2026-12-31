import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { useTranslation } from 'react-i18next'

import Modal from '~/components/molecules/modal'
import { Button, Flex, Text } from '~/components/ui'

type Props = {
  open: boolean
  onClose: () => void
}

type Step = 'explain' | 'asking' | 'declined' | 'allowed'

/** A note that travels from the clipboard into another window */
function Picture({ isDone }: { isDone: boolean }) {
  return (
    <svg
      viewBox="0 0 440 150"
      className="w-full max-w-[440px] text-slate-300 dark:text-slate-600"
      fill="none"
      aria-hidden="true"
    >
      <path
        d="M34 88c-9-34 17-61 60-63 41-2 71 6 99 9 35 4 62-17 101-14 56 4 118 27 112 70-6 42-60 46-111 44-40-2-63-12-104-8-41 5-141 11-157-38Z"
        className="fill-green-100/70 dark:fill-green-900/20"
      />
      {/* The clipboard */}
      <path
        d="M74 47c0-6 4-9 10-9h44c6 0 10 3 10 9l1 60c0 6-4 9-10 9H84c-6 0-10-3-10-9V47Z"
        className="fill-white dark:fill-slate-800"
        stroke="currentColor"
        strokeWidth="2"
      />
      <path
        d="M94 38c0-6 5-10 12-10s12 4 12 10c0 4-3 6-7 6H101c-4 0-7-2-7-6Z"
        className="fill-green-200 dark:fill-green-800"
        stroke="currentColor"
        strokeWidth="2"
      />
      <path
        d="M87 62c8-1 26 1 38 0M87 75c9 1 21-1 30 0M87 88c6-1 15 1 22 0"
        stroke="currentColor"
        strokeWidth="3"
        strokeLinecap="round"
      />
      {/* The way to the other window */}
      <path
        d="M152 82c26-27 62-31 98-10"
        className="stroke-green-400 dark:stroke-green-600"
        strokeWidth="3"
        strokeLinecap="round"
        strokeDasharray="1 9"
      />
      <path
        d="M241 60c4 4 7 8 10 13-6 1-11 2-16 4"
        className="stroke-green-400 dark:stroke-green-600"
        strokeWidth="3"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      {/* The other window */}
      <path
        d="M268 42c0-7 4-10 11-10h86c7 0 11 4 11 10l1 63c0 7-4 11-11 11h-87c-7 0-11-4-11-11V42Z"
        className="fill-white dark:fill-slate-800"
        stroke="currentColor"
        strokeWidth="2"
      />
      <path d="M268 53c30-1 78 1 108 0" stroke="currentColor" strokeWidth="2" />
      <path
        d="M283 71c12-1 42 1 60 0M283 85c10 1 30-1 42 0"
        className={
          isDone ? 'stroke-green-500 dark:stroke-green-500' : 'stroke-current opacity-50'
        }
        strokeWidth="3"
        strokeLinecap="round"
      />
      {isDone && (
        <path
          d="M338 95c4 3 6 6 8 10 5-10 11-17 19-23"
          className="stroke-green-500 animate-in fade-in duration-700"
          strokeWidth="5"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      )}
    </svg>
  )
}

/**
 * On Wayland the desktop asks the user before an app can press keys in others. This says why, before
 * that dialog opens. Without it PasteBar copies, and Ctrl+V pastes.
 */
export default function ModalLinuxPastePermission({ open, onClose }: Props) {
  const { t } = useTranslation()
  const [step, setStep] = useState<Step>('explain')

  useEffect(() => {
    if (step !== 'allowed') {
      return
    }
    const timeout = setTimeout(onClose, 2500)
    return () => clearTimeout(timeout)
  }, [step])

  const ask = async () => {
    setStep('asking')
    const answer = await invoke<string>('ask_paste_permission').catch(() => 'notAsked')
    setStep(answer === 'allowed' ? 'allowed' : 'declined')
  }

  // Closed without an answer is a no. Otherwise PasteBar asks again at the next paste.
  const close = () => {
    if (step === 'explain') {
      invoke('decline_paste_permission').catch(console.error)
    }
    onClose()
  }

  // Also before, because the window of the desktop covers this one
  const howToAllow = t(
    'In the window that opens, turn on the switch, then choose Share or Allow.',
    { ns: 'common2' }
  )
  const text = {
    explain: t(
      'So that a click in PasteBar can paste for you, your desktop asks for your permission once. It calls this remote control. PasteBar only presses the paste, Enter and Tab keys. It cannot see your screen.',
      { ns: 'common2' }
    ),
    asking: howToAllow,
    declined: t(
      'That is fine. PasteBar copies the item, and you paste it with Ctrl+V. If you change your mind, PasteBar asks again after its next start.',
      { ns: 'common2' }
    ),
    allowed: t('All set. PasteBar can paste into your other apps now.', {
      ns: 'common2',
    }),
  }[step]

  return (
    <Modal open={open} handleClose={close} isLargeModal>
      <Modal.Body className="dark:bg-green-950/30 bg-green-50/30 relative max-w-[520px]">
        <Modal.Header handleClose={close}>
          <h1 className="font-semibold text-center w-full">
            {t('Let PasteBar paste for you', { ns: 'common2' })}
          </h1>
        </Modal.Header>
        <Modal.Content className="!pt-2 w-full !pb-5 items-center flex flex-col gap-4">
          <Picture isDone={step === 'allowed'} />
          <div aria-live="polite" className="w-[92%] min-h-[84px]">
            <Text className="text-sm leading-relaxed text-center">{text}</Text>
            {step === 'explain' && (
              <Text className="text-sm leading-relaxed text-center font-semibold mt-3">
                {howToAllow}
              </Text>
            )}
            {step === 'asking' && (
              <Text className="text-sm leading-relaxed text-center mt-3">
                {t('If you do not see it, look for it among your open windows.', {
                  ns: 'common2',
                })}
              </Text>
            )}
          </div>
        </Modal.Content>
        <Modal.Footer className="!pt-0 !pb-5">
          <Flex className="w-full justify-center gap-3">
            {step === 'explain' || step === 'asking' ? (
              <>
                <Button
                  size="sm"
                  autoFocus
                  disabled={step === 'asking'}
                  onClick={ask}
                  className="dark:text-green-950 text-white bg-green-500 dark:bg-green-600 hover:bg-green-600 dark:hover:bg-green-700 h-10 px-6"
                >
                  {step === 'asking'
                    ? t('Waiting for your answer', { ns: 'common2' })
                    : t('Continue', { ns: 'common2' })}
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={close}
                  className="hover:bg-slate-200 dark:hover:bg-slate-900 h-10 px-6"
                >
                  {t('Not now', { ns: 'common2' })}
                </Button>
              </>
            ) : (
              <Button
                variant="ghost"
                size="sm"
                onClick={close}
                className="hover:bg-slate-200 dark:hover:bg-slate-900 h-10 px-6"
              >
                {t('Close', { ns: 'common' })}
              </Button>
            )}
          </Flex>
        </Modal.Footer>
      </Modal.Body>
    </Modal>
  )
}
