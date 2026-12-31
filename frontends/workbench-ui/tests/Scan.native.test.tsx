import React from 'react'
import { render, screen, userEvent } from '@testing-library/react-native'
import { DeviceList, GattDetails, ScanOverview } from '../src'

it('binds each Connect button to its sighting, including repeated names and zero RSSI', async () => {
  const first = jest.fn()
  const second = jest.fn()
  render(
    <DeviceList devices={[
      { key: 'a', name: 'peer', rssi: 0, connectLabel: 'First', onConnect: first, disabled: true },
      { key: 'b', name: 'peer', rssi: null, connectLabel: 'Second', onConnect: second },
    ]} />,
  )
  expect(screen.getByText('0 dBm peer')).toBeOnTheScreen()
  expect(screen.getByText('? peer')).toBeOnTheScreen()
  const disabled = screen.getByRole('button', { name: 'First' })
  expect(disabled).toBeDisabled()
  await userEvent.press(disabled)
  await userEvent.press(screen.getByRole('button', { name: 'Second' }))
  expect(first).not.toHaveBeenCalled()
  expect(second).toHaveBeenCalledTimes(1)
})

it('keeps native test IDs and multiline observations without inventing a connect capability', () => {
  render(
    <>
      <ScanOverview phase={{ value: 'running', id: 'phase' }} resultCount={2} />
      <DeviceList data-testid="samples" samples={['first', 'second']} />
      <GattDetails rows={['same', 'same']} rowsId="services" value="last value" />
    </>,
  )
  expect(screen.getByTestId('phase')).toHaveTextContent(/^running$/)
  expect(screen.getByTestId('samples').props.children).toBe('first\n\nsecond')
  expect(screen.getByTestId('services').props.children).toBe('same\nsame')
  expect(screen.getByText('last value')).toBeOnTheScreen()
  expect(screen.queryByRole('button')).toBeNull()
})
