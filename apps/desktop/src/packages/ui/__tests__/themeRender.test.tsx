// Light + dark render guard: every shared primitive renders in both modes and
// never paints a colour literal inline. Actual colour values live in the theme
// contract, so anything hardcoded here would survive theme switching and is a
// regression by definition.
import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { Badge } from '../primitives/Badge';
import { Button } from '../primitives/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem } from '../primitives/DropdownMenu';
import { Input } from '../primitives/Input';
import { Progress } from '../primitives/progress';
import { Separator } from '../primitives/separator';
import { Spinner } from '../primitives/Spinner';
import { Tabs } from '../primitives/Tabs';
import { TooltipContent } from '../primitives/tooltip';

const LITERAL = /#(?:[0-9a-fA-F]{3,8})\b|rgba?\(/;

function Sample() {
  return (
    <div>
      <Badge variant="success">synced</Badge>
      <Button>Save</Button>
      <Input aria-label="Name" defaultValue="haru" />
      <Progress value={42} aria-label="Progress" />
      <Tabs
        tabs={[
          { id: 'one', label: 'One' },
          { id: 'two', label: 'Two' },
        ]}
        activeTab="one"
        onChange={() => {}}
      />
      <Separator />
      <Spinner label="Working" />
      <TooltipContent>Hint</TooltipContent>
      <DropdownMenu open>
        <DropdownMenuContent>
          <DropdownMenuItem>Rename</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}

afterEach(() => {
  cleanup();
  document.documentElement.className = '';
  delete document.documentElement.dataset.themeMode;
});

describe.each([
  ['dark', 'theme-dark'],
  ['light', 'theme-light'],
] as const)('%s mode render', (mode, themeClass) => {
  it('renders without inline colour literals', () => {
    document.documentElement.dataset.themeMode = mode;
    document.documentElement.classList.add(themeClass);

    render(<Sample />);
    expect(screen.getByText('synced')).toBeInTheDocument();
    expect(screen.getByRole('menu')).toBeInTheDocument();

    const styled = Array.from(document.querySelectorAll<HTMLElement>('[style]'));
    expect(styled.length).toBeGreaterThan(0);
    for (const element of styled) {
      expect(element.getAttribute('style') ?? '').not.toMatch(LITERAL);
    }
  });
});
